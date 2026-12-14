"""Disposable end-to-end HTTP fixture. Run only through mac-validation.sh.

No real user or external IdP is used. Plain HTTP is restricted to the local
test service. The proof target is the configured logical HTTPS endpoint.
"""
from __future__ import annotations
import base64
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "sdks" / "python"))
from qauth.v3 import NativeClient

ISSUER = "https://qauth.example.test/"
TENANT = "mac-fixture"
APP = "mac-fixture-app"
REDIRECT = "https://client.example.test/callback"
AUDIENCE = "https://resource.example.test"
POLICY = "urn:qauth:mac-fixture:resource"
ENDPOINT = ISSUER + "v3/token"
RESOURCE = ISSUER + "v3/resource"
SUBJECT = "synthetic-user"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def main() -> None:
    if os.environ.get("QAUTH_RUN_DISPOSABLE_FIXTURE") != "1":
        raise RuntimeError("explicit disposable fixture opt-in required")
    port = int(os.environ["QAUTH_FIXTURE_HTTP_PORT"])
    if not 1024 <= port <= 65535:
        raise RuntimeError("invalid local fixture port")
    base = f"http://127.0.0.1:{port}"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    container = os.environ["QAUTH_FIXTURE_CONTAINER"]
    if not container.startswith("qauth-mac-"):
        raise RuntimeError("refusing non-fixture database")
    tools = os.environ["QAUTH_FIXTURE_DEV_TOOLS"]
    keys_dir = os.environ["QAUTH_FIXTURE_KEYS_DIR"]
    binary = os.environ["QAUTH_FIXTURE_CLIENT"]

    def request(path, payload=None, headers=None, expected=200):
        data = None if payload is None else json.dumps(payload).encode()
        request_headers = dict(headers or {})
        if data is not None:
            request_headers["Content-Type"] = "application/json"
        req = urllib.request.Request(base + path, data=data, headers=request_headers)
        try:
            with opener.open(req, timeout=10) as reply:
                assert reply.status == expected, "unexpected success response"
                assert reply.headers.get("Cache-Control") == "no-store"
                return json.loads(reply.read(262144))
        except urllib.error.HTTPError as exc:
            if exc.code != expected:
                raise RuntimeError(f"unexpected HTTP status {exc.code}, expected {expected}") from None
            return None

    admin_bin = os.environ["QAUTH_FIXTURE_ADMIN"]

    def admin(command, **fields):
        # Registration goes through the audited control plane, never raw SQL.
        payload = json.dumps(dict(tenant=TENANT, issuer=ISSUER, **fields)).encode()
        done = subprocess.run([admin_bin, command], input=payload, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, check=False)
        reply = json.loads(done.stdout or b"{}")
        return done.returncode, reply

    def admin_ok(command, **fields):
        code, reply = admin(command, **fields)
        assert code == 0 and reply.get("ok") is True, "admin command failed: " + command
        return reply

    def admin_setup(command, **fields):
        # The three SDK runs share one database: an existing registration is fine.
        code, reply = admin(command, **fields)
        assert (code == 0 and reply.get("ok") is True) or \
            reply.get("error") == "rejected by database (23505)", "admin setup failed: " + command

    def probe(path, method="GET"):
        req = urllib.request.Request(base + path, method=method)
        try:
            with opener.open(req, timeout=10) as reply:
                return reply.status, reply.headers, json.loads(reply.read(4096))
        except urllib.error.HTTPError as exc:
            return exc.code, exc.headers, json.loads(exc.read(4096) or b"{}")

    # Readiness checks both runtime roles and the migrated schema.
    status, headers, body = probe("/readyz")
    assert status == 200 and body == {"status": "ready"}, "service not ready"
    for path, method, expected in [("/no-such-route", "GET", 404),
                                   ("/v3/token", "GET", 405),
                                   ("/v3/resource", "DELETE", 405)]:
        status, headers, body = probe(path, method)
        assert status == expected and "error" in body, "unexpected fallback " + path
        assert headers.get("Cache-Control") == "no-store"
        assert headers.get("X-Content-Type-Options") == "nosniff"
        assert headers.get("Referrer-Policy") == "no-referrer"
        assert headers.get("X-Frame-Options") == "DENY"

    with NativeClient(binary) as client:
        public = client.call("public_keys")
        assert public["profile"] == "qauth-v3-experimental"
        key_id = public["key_id"]
        assert isinstance(key_id,str) and len(key_id)==64
        admin_setup("create-scope")
        admin_setup("create-subject", subject=SUBJECT)
        admin_setup("create-application", application_id=APP)
        admin_setup("add-redirect", application_id=APP, redirect_uri=REDIRECT,
                    audience=AUDIENCE, policy_ref=POLICY)
        # Proof of possession of both client keys; single use.
        enrollment = client.call("enrollment_proof", tenant=TENANT, issuer=ISSUER,
                                 application_id=APP)
        assert enrollment["client"] == public["client"]
        enrolled = admin_ok("enroll-key", application_id=APP, client=enrollment["client"],
                            proof=enrollment["proof"])
        assert enrolled["key_id"] == key_id
        code, _ = admin("enroll-key", application_id=APP, client=enrollment["client"],
                        proof=enrollment["proof"])
        assert code != 0, "enrollment proof replay must be refused"
        # No signing capability is present in the client bridge.
        def login():
            pkce=client.call("pkce")
            now=int(time.time())
            claims=dict(adapter="mac-fixture-adapter",issuer=ISSUER,tenant=TENANT,subject=SUBJECT,
                application_id=APP,redirect_uri=REDIRECT,audience=AUDIENCE,policy_ref=POLICY,
                client_id=key_id,code_challenge=pkce["challenge"],assertion_id=secrets.token_hex(16),
                issued_at=now-1,expires_at=now+90)
            env=dict(os.environ,QAUTH_DEV_TOOLS="1")
            assertion=subprocess.run([tools,"assertion",keys_dir],input=json.dumps(claims).encode(),
                stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,check=True,env=env).stdout.decode()
            code=request("/v3/authorization-code",{"assertion":assertion})["code"]
            request("/v3/authorization-code",{"assertion":assertion},expected=401)
            exchange=client.call("code_exchange",tenant=TENANT,issuer=ISSUER,endpoint=ENDPOINT,
                code=code,verifier=pkce["verifier"],application_id=APP,redirect_uri=REDIRECT)
            issued=request("/v3/token",exchange)
            request("/v3/token",exchange,expected=401)
            assert issued["token_type"]=="QAuth"
            return issued

        def resource(token, expected=200, headers=None):
            signed=headers or client.call("resource_headers",token=token,method="GET",target=RESOURCE)
            return request("/v3/resource",headers=signed,expected=expected)

        def session(op, secret):
            return client.call(op,tenant=TENANT,issuer=ISSUER,endpoint=ENDPOINT,
                refresh_token=secret,application_id=APP)

        issued=login()
        headers=client.call("resource_headers",token=issued["access_token"],method="GET",target=RESOURCE)
        assert resource(issued["access_token"],headers=headers)["authorized"] is True
        resource(issued["access_token"],expected=401,headers=headers)
        refresh=session("refresh",issued["refresh_token"])
        rotated=request("/v3/token",refresh)
        assert rotated["refresh_token"]!=issued["refresh_token"]
        request("/v3/token",refresh,expected=401)
        resource(rotated["access_token"])
        # Freshly signed reuse revokes the whole grant.
        request("/v3/token",session("refresh",issued["refresh_token"]),expected=401)
        resource(rotated["access_token"],expected=401)
        new=login()
        resource(new["access_token"])
        logout=session("logout",new["refresh_token"])
        assert request("/v3/token",logout)["revoked"] is True
        resource(new["access_token"],expected=401)
        request("/v3/token",session("refresh",new["refresh_token"]),expected=401)
        if os.environ.get("QAUTH_FIXTURE_ROTATE") == "1":
            # Issuer key rotation and compromise through the sealed keystore.
            keys_bin = os.environ["QAUTH_FIXTURE_KEYS_BIN"]
            wait = float(os.environ.get("QAUTH_FIXTURE_KEY_WAIT", "2.5"))

            def keys(*args):
                done = subprocess.run([keys_bin, *args], stdout=subprocess.PIPE,
                                      stderr=subprocess.DEVNULL, check=False)
                reply = json.loads(done.stdout or b"{}")
                assert done.returncode == 0 and reply.get("ok") is True, "qauth-keys " + args[0]
                return reply

            def header_key(token):
                raw = base64.urlsafe_b64decode(token + "=" * (-len(token) % 4))
                return raw[2:34].hex()

            def published():
                meta = request("/.well-known/qauth-configuration")
                return {k["key_id"] for k in meta["keys"]}, meta["key_id"]

            before = login()
            old_key = header_key(before["access_token"])
            assert published()[1] == old_key
            new_key = keys("generate")["key"]["key_id"]
            time.sleep(wait)
            after = login()
            assert header_key(after["access_token"]) == new_key, "new tokens use the new key"
            ids, current = published()
            assert current == new_key and {old_key, new_key} <= ids
            resource(before["access_token"])  # overlap: old tokens still verify
            resource(after["access_token"])
            refreshed = request("/v3/token", session("refresh", before["refresh_token"]))
            assert header_key(refreshed["access_token"]) == new_key
            keys("retire", old_key, "--compromised")
            time.sleep(wait)
            resource(refreshed["access_token"])
            ids, current = published()
            assert old_key not in ids and current == new_key
            # A token signed with the compromised key no longer verifies.
            old_only = client.call("resource_headers", token=before["access_token"], method="GET",
                                   target=RESOURCE)
            request("/v3/resource", headers=old_only, expected=401)
        if os.environ.get("QAUTH_FIXTURE_POLICY_DB") == "1":
            # Live policy lifecycle: tighten, observe 403, roll back, observe 200.
            current = [p for p in admin_ok("list-policies")["policies"]
                       if p["policy_ref"] == POLICY and p["active"]]
            assert len(current) == 1, "one active fixture policy"
            deny_doc = {"id": POLICY, "version": "fixture-deny", "issuer": ISSUER,
                        "rules": [{"effect": "deny", "resources": ["demo/resource"],
                                   "actions": ["read"]}]}
            deny = admin_ok("publish-policy", policy_ref=POLICY, document=deny_doc)
            assert deny["active"] is False
            live = login()
            resource(live["access_token"])
            admin_ok("activate-policy", policy_ref=POLICY, version=deny["version"],
                     document_sha256=deny["document_sha256"])
            time.sleep(float(os.environ.get("QAUTH_FIXTURE_POLICY_WAIT", "2.5")))
            resource(live["access_token"], expected=403)
            admin_ok("activate-policy", policy_ref=POLICY, version=current[0]["version"],
                     document_sha256=current[0]["document_sha256"])
            time.sleep(float(os.environ.get("QAUTH_FIXTURE_POLICY_WAIT", "2.5")))
            resource(live["access_token"])
        if os.environ.get("QAUTH_FIXTURE_PERSISTENT") == "1":
            # A sealed persistent identity survives engine restarts: enroll once,
            # restart the engine, log in again without re-enrolling.
            import tempfile
            with tempfile.TemporaryDirectory() as tmp:
                kek = os.path.join(tmp, "client.kek")
                fd = os.open(kek, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
                os.write(fd, base64.urlsafe_b64encode(secrets.token_bytes(32)).rstrip(b"="))
                os.close(fd)
                env = dict(os.environ, QAUTH_CLIENT_KEY_FILE=os.path.join(tmp, "client.key"),
                           QAUTH_CLIENT_KEK_FILE=kek, QAUTH_CLIENT_PROFILE="smoke-device")
                engine = os.environ["QAUTH_NATIVE_ENGINE"]
                ids = []
                for round_ in (1, 2):
                    with NativeClient(engine, env=env) as device:
                        info = device.call("public_keys")
                        assert info["persistent"] is True
                        ids.append(info["key_id"])
                        if round_ == 1:
                            e = device.call("enrollment_proof", tenant=TENANT, issuer=ISSUER,
                                            application_id=APP)
                            admin_ok("enroll-key", application_id=APP, client=e["client"],
                                     proof=e["proof"])
                        pkce = device.call("pkce")
                        now = int(time.time())
                        claims = dict(adapter="mac-fixture-adapter", issuer=ISSUER, tenant=TENANT,
                                      subject=SUBJECT, application_id=APP, redirect_uri=REDIRECT,
                                      audience=AUDIENCE, policy_ref=POLICY, client_id=info["key_id"],
                                      code_challenge=pkce["challenge"],
                                      assertion_id=secrets.token_hex(16),
                                      issued_at=now - 1, expires_at=now + 90)
                        assertion = subprocess.run(
                            [tools, "assertion", keys_dir], input=json.dumps(claims).encode(),
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True,
                            env=dict(os.environ, QAUTH_DEV_TOOLS="1")).stdout.decode()
                        code = request("/v3/authorization-code", {"assertion": assertion})["code"]
                        issued = request("/v3/token", device.call(
                            "code_exchange", tenant=TENANT, issuer=ISSUER, endpoint=ENDPOINT,
                            code=code, verifier=pkce["verifier"], application_id=APP,
                            redirect_uri=REDIRECT))
                        signed = device.call("resource_headers", token=issued["access_token"],
                                             method="GET", target=RESOURCE)
                        assert request("/v3/resource", headers=signed)["authorized"] is True
                assert ids[0] == ids[1], "same identity after restart"
        if os.environ.get("QAUTH_FIXTURE_WITHDRAW_APP") == "1":
            third=login()
            resource(third["access_token"])
            admin_ok("withdraw", kind="application", application_id=APP)
            resource(third["access_token"],expected=401)
        print("PASS: signed handoff, code exchange, resource proof/replay, rotation, reuse revocation and logout" +
              (", key rotation/compromise" if os.environ.get("QAUTH_FIXTURE_ROTATE") == "1" else "") +
              (", persistent client identity" if os.environ.get("QAUTH_FIXTURE_PERSISTENT") == "1" else "") +
              (", live policy tighten/rollback" if os.environ.get("QAUTH_FIXTURE_POLICY_DB") == "1" else "") +
              (", application withdrawal" if os.environ.get("QAUTH_FIXTURE_WITHDRAW_APP") == "1" else ""))


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        # Do not echo assertion, credentials, request objects or subprocess stdout.
        print("FAIL: disposable QAuth HTTP fixture ("+type(exc).__name__+")",file=sys.stderr)
        sys.exit(1)
