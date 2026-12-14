"""Disposable end-to-end OIDC adapter fixture. Run only through mac-validation.sh.

Drives the browser flow the way a browser and a native app would:
enrollment ticket -> /v3/login -> provider -> callback -> consent -> QAuth
code -> token -> protected resource, then a remembered-consent login and a
set of negative cases. The provider is the TEST-ONLY mock in qauth-dev-tools
(the reference integration provider, Keycloak, is exercised separately; see
deploy/keycloak/README.md). Public HTTPS URLs are logical; requests go to the
loopback services. No real identity is used.
"""
from __future__ import annotations

import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "sdks" / "python"))
from qauth.v3 import NativeClient  # noqa: E402

ISSUER = "https://qauth.example.test/"
TENANT = "mac-fixture"
APP = "mac-fixture-app"
REDIRECT = "https://client.example.test/callback"
AUDIENCE = "https://resource.example.test"
POLICY = "urn:qauth:mac-fixture:resource"
ENDPOINT = ISSUER + "v3/token"
RESOURCE = ISSUER + "v3/resource"
ADAPTER_PUBLIC = "https://login.example.test"
COOKIE = "__Host-qauth_tx"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())


def call(url, data=None, headers=None, method=None):
    req = urllib.request.Request(url, data=data, headers=dict(headers or {}), method=method)
    try:
        with OPENER.open(req, timeout=15) as r:
            return r.status, r.headers, r.read(262144)
    except urllib.error.HTTPError as e:
        return e.code, e.headers, e.read(262144)


def main() -> None:
    if os.environ.get("QAUTH_RUN_DISPOSABLE_FIXTURE") != "1":
        raise RuntimeError("explicit disposable fixture opt-in required")
    qauth = "http://127.0.0.1:" + str(int(os.environ["QAUTH_FIXTURE_HTTP_PORT"]))
    adapter = "http://127.0.0.1:" + str(int(os.environ["QAUTH_FIXTURE_ADAPTER_PORT"]))
    idp = "http://127.0.0.1:" + str(int(os.environ["QAUTH_FIXTURE_IDP_PORT"]))
    # "mock" (qauth-dev-tools, supports fault modes) or "keycloak" (real login
    # form; fault modes are not available there).
    provider = os.environ.get("QAUTH_FIXTURE_PROVIDER", "mock")
    assert provider in ("mock", "keycloak")

    def local(url: str) -> str:
        # Logical public adapter URL -> loopback service.
        assert url.startswith(ADAPTER_PUBLIC + "/"), "unexpected redirect target"
        return adapter + url[len(ADAPTER_PUBLIC):]

    def set_mode(mode: str) -> None:
        status, _, _ = call(idp + "/test/mode", mode.encode(), method="POST")
        assert status == 204, "mock mode"

    def cookie_from(headers) -> str:
        values = headers.get_all("Set-Cookie") or []
        assert len(values) == 1, "exactly one Set-Cookie"
        v = values[0]
        for attr in ("Path=/", "Secure", "HttpOnly", "SameSite=Lax"):
            assert attr in v, "cookie attribute " + attr
        assert v.startswith(COOKIE + "=") and "Domain" not in v
        return v.split(";", 1)[0]

    def login_url(client, pkce, state, ticket=None, redirect=REDIRECT, key_id=None):
        q = dict(application_id=APP, redirect_uri=redirect, audience=AUDIENCE, policy_ref=POLICY,
                 client_id=key_id or client.call("public_keys")["key_id"],
                 code_challenge=pkce["challenge"], code_challenge_method="S256", state=state)
        if ticket:
            q["enrollment_ticket"] = ticket
        return adapter + "/v3/login?" + urllib.parse.urlencode(q)

    def start(client, pkce, state, ticket=None):
        """login -> provider -> returns (cookie, callback URL at the adapter)."""
        status, headers, _ = call(login_url(client, pkce, state, ticket))
        assert status == 303, f"login status {status}"
        cookie = cookie_from(headers)
        authorize = headers["Location"]
        assert authorize.startswith(idp + "/"), "redirect to configured provider"
        params = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(authorize).query))
        assert params["code_challenge_method"] == "S256" and params["response_type"] == "code"
        assert "nonce" in params and "openid" in params["scope"].split()
        status, headers, page = call(authorize)
        if provider == "keycloak":
            status, headers = keycloak_login(status, headers, page)
        assert status in (302, 303, 307), "provider redirect"
        return cookie, local(headers["Location"])

    def keycloak_login(status, headers, page):
        """Submit Keycloak's login form with the disposable fixture user."""
        if status in (302, 303):  # existing Keycloak session: no form
            return status, headers
        assert status == 200, "keycloak login page"
        jar = "; ".join(c.split(";", 1)[0] for c in (headers.get_all("Set-Cookie") or []))
        action = re.search(rb'<form[^>]*id="kc-form-login"[^>]*action="([^"]+)"', page)
        assert action, "keycloak login form"
        url = action.group(1).decode().replace("&amp;", "&")
        assert url.startswith(idp + "/"), "form posts to the provider"
        body = urllib.parse.urlencode({
            "username": os.environ["QAUTH_FIXTURE_KEYCLOAK_USER"],
            "password": os.environ["QAUTH_FIXTURE_KEYCLOAK_PASSWORD"],
            "credentialId": "",
        }).encode()
        status, headers, _ = call(url, body, {"Content-Type": "application/x-www-form-urlencoded",
                                              "Cookie": jar})
        return status, headers

    def app_redirect(headers):
        location = headers["Location"]
        assert location.startswith(REDIRECT + "?"), "redirect to registered URI only"
        return dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(location).query))

    def exchange_and_use(client, pkce, code):
        exchange = client.call("code_exchange", tenant=TENANT, issuer=ISSUER, endpoint=ENDPOINT,
                               code=code, verifier=pkce["verifier"], application_id=APP,
                               redirect_uri=REDIRECT)
        status, _, body = call(qauth + "/v3/token", json.dumps(exchange).encode(),
                               {"Content-Type": "application/json"})
        assert status == 200, f"token status {status}"
        issued = json.loads(body)
        headers = client.call("resource_headers", token=issued["access_token"], method="GET",
                              target=RESOURCE)
        status, _, body = call(qauth + "/v3/resource", headers=headers)
        assert status == 200 and json.loads(body)["authorized"] is True, "resource"

    engine = os.environ["QAUTH_NATIVE_ENGINE"]
    with NativeClient(engine) as client:
        # Self-service enrollment ticket from a verified proof of possession.
        e = client.call("enrollment_proof", tenant=TENANT, issuer=ISSUER, application_id=APP)
        body = json.dumps({"application_id": APP, "client": e["client"], "proof": e["proof"]})
        status, _, reply = call(adapter + "/v3/enrollment-requests", body.encode(),
                                {"Content-Type": "application/json"})
        assert status == 200, f"enrollment request {status}"
        ticket = json.loads(reply)["enrollment_ticket"]
        status, _, _ = call(adapter + "/v3/enrollment-requests", body.encode(),
                            {"Content-Type": "application/json"})
        assert status == 400, "enrollment proof replay refused"

        # Refusals before any redirect: unregistered redirect, unenrolled key.
        pkce = client.call("pkce")
        status, headers, _ = call(login_url(client, pkce, "s", redirect="https://evil.example.test/cb"))
        assert status == 400 and "Location" not in headers
        status, headers, _ = call(login_url(client, pkce, "s"))
        assert status == 400 and "Location" not in headers, "unenrolled key without ticket"

        # Full first login with consent and enrollment.
        state = "app-state-" + os.urandom(8).hex()
        cookie, callback = start(client, pkce, state, ticket)
        status, _, _ = call(callback)
        assert status == 400, "callback without cookie"
        parts = urllib.parse.urlsplit(callback)
        q = dict(urllib.parse.parse_qsl(parts.query))
        tampered = callback.replace("state=" + urllib.parse.quote(q["state"], safe=""), "state=x")
        status, _, _ = call(tampered, headers={"Cookie": cookie})
        assert status == 400, "tampered state"
        status, headers, _ = call(callback, headers={"Cookie": cookie})
        assert status == 303 and headers["Location"] == "/v3/consent", "consent required"
        status, headers, page = call(adapter + "/v3/consent", headers={"Cookie": cookie})
        assert status == 200
        csp = headers["Content-Security-Policy"]
        assert "form-action 'self' https://client.example.test" in csp
        assert b"register a new device key" in page
        csrf = re.search(rb'name="csrf" value="([A-Za-z0-9_-]{43})"', page).group(1).decode()
        form = lambda token, decision: urllib.parse.urlencode(  # noqa: E731
            {"csrf": token, "decision": decision}).encode()
        form_headers = {"Cookie": cookie, "Content-Type": "application/x-www-form-urlencoded",
                        "Origin": ADAPTER_PUBLIC}
        status, _, _ = call(adapter + "/v3/consent", form("A" * 43, "approve"), form_headers)
        assert status == 400, "wrong CSRF token"
        status, _, _ = call(adapter + "/v3/consent", form(csrf, "approve"),
                            dict(form_headers, Origin="https://evil.example.test"))
        assert status == 400, "cross-site origin"
        status, headers, _ = call(adapter + "/v3/consent", form(csrf, "approve"), form_headers)
        assert status == 303, f"approve status {status}"
        assert "Max-Age=0" in headers["Set-Cookie"]
        params = app_redirect(headers)
        assert params["state"] == state and params["iss"] == ISSUER and "code" in params
        exchange_and_use(client, pkce, params["code"])
        status, _, _ = call(callback, headers={"Cookie": cookie})
        assert status == 400, "callback replay after completion"
        status, _, _ = call(login_url(client, client.call("pkce"), "s2", ticket))
        assert status == 400, "consumed ticket"

        # Second login: key now enrolled, consent remembered -> straight back.
        pkce = client.call("pkce")
        cookie, callback = start(client, pkce, "second")
        status, headers, _ = call(callback, headers={"Cookie": cookie})
        assert status == 303, "remembered consent"
        params = app_redirect(headers)
        assert params["state"] == "second"
        exchange_and_use(client, pkce, params["code"])

        # Every faulty provider behaviour ends in access_denied, never a code.
        for mode in () if provider == "keycloak" else ("wrong_nonce", "wrong_audience", "wrong_issuer", "expired",
                     "bad_signature", "no_id_token", "deny_login"):
            set_mode(mode)
            cookie, callback = start(client, client.call("pkce"), "neg-" + mode)
            status, headers, _ = call(callback, headers={"Cookie": cookie})
            assert status == 303, f"{mode}: status {status}"
            params = app_redirect(headers)
            assert params.get("error") == "access_denied" and "code" not in params, mode
            assert params["state"] == "neg-" + mode
        set_mode("normal")

        # Consent denial is returned to the app as access_denied.
        other = NativeClient(engine)
        try:
            e = other.call("enrollment_proof", tenant=TENANT, issuer=ISSUER, application_id=APP)
            body = json.dumps({"application_id": APP, "client": e["client"], "proof": e["proof"]})
            status, _, reply = call(adapter + "/v3/enrollment-requests", body.encode(),
                                    {"Content-Type": "application/json"})
            assert status == 200
            cookie, callback = start(other, other.call("pkce"), "deny",
                                     json.loads(reply)["enrollment_ticket"])
            status, headers, _ = call(callback, headers={"Cookie": cookie})
            assert status == 303 and headers["Location"] == "/v3/consent"
            _, _, page = call(adapter + "/v3/consent", headers={"Cookie": cookie})
            csrf = re.search(rb'name="csrf" value="([A-Za-z0-9_-]{43})"', page).group(1).decode()
            status, headers, _ = call(adapter + "/v3/consent", form(csrf, "deny"),
                                      dict(form_headers, Cookie=cookie))
            params = app_redirect(headers)
            assert params.get("error") == "access_denied" and "code" not in params
        finally:
            other.close()

    status, _, body = call(adapter + "/readyz")
    assert status == 200, "adapter readiness"
    print("PASS: OIDC adapter flow via " + provider + " (enrollment ticket, consent, CSRF/origin, "
          "remembered consent, " + ("provider faults, " if provider == "mock" else "") + "denial)")


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:  # noqa: BLE001
        print("FAIL: disposable OIDC adapter fixture (" + type(exc).__name__ + ")", file=sys.stderr)
        sys.exit(1)
