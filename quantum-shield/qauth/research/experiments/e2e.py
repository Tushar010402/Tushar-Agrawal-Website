"""QAuth research experiments against two live qauth-http instances that share
one disposable PostgreSQL database. Run only through run-e2e.sh.

Synthetic identities, keys and payments only. Every experiment records what
was sent and what came back; results go to $QAUTH_RESEARCH_OUT/results.json.
Nothing here weakens a check: refusals are the expected outcomes being
measured, and any unexpected acceptance fails the run.
"""
from __future__ import annotations

import base64
import concurrent.futures
import http.client
import json
import os
import secrets
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdks" / "python"))
from qauth.v3 import NativeClient  # noqa: E402

ISSUER = "https://qauth.example.test/"
TENANT = "mac-fixture"
APP = "mac-fixture-app"
REDIRECT = "https://client.example.test/callback"
AUDIENCE = "https://resource.example.test"
POLICY = "urn:qauth:mac-fixture:resource"
ENDPOINT = ISSUER + "v3/token"
PAY_PATH = "/v3/demo/payments"
PAY_TARGET = ISSUER + "v3/demo/payments"
SUBJECT = "synthetic-user"

if os.environ.get("QAUTH_RUN_DISPOSABLE_FIXTURE") != "1":
    raise SystemExit("explicit disposable fixture opt-in required")
PORTS = {"A": int(os.environ["QAUTH_RESEARCH_PORT_A"]), "B": int(os.environ["QAUTH_RESEARCH_PORT_B"])}
OUT = Path(os.environ["QAUTH_RESEARCH_OUT"])
ENGINE = os.environ["QAUTH_FIXTURE_CLIENT"]
TOOLS = os.environ["QAUTH_FIXTURE_DEV_TOOLS"]
KEYS_DIR = os.environ["QAUTH_FIXTURE_KEYS_DIR"]
ADMIN = os.environ["QAUTH_FIXTURE_ADMIN"]
RESULTS: dict[str, object] = {}


def note(section: str, value: object) -> None:
    RESULTS[section] = value
    print(f"[{section}] {json.dumps(value, sort_keys=True)[:400]}", flush=True)


def call(instance: str, method: str, path: str, headers: dict | None = None,
         body: bytes | None = None, timeout: float = 15.0) -> tuple[int, dict]:
    conn = http.client.HTTPConnection("127.0.0.1", PORTS[instance], timeout=timeout)
    try:
        h = dict(headers or {})
        if body is not None:
            h["Content-Type"] = "application/json"
        conn.request(method, path, body=body, headers=h)
        reply = conn.getresponse()
        raw = reply.read(262144)
        try:
            return reply.status, json.loads(raw or b"{}")
        except ValueError:
            return reply.status, {}
    finally:
        conn.close()


def must(cond: bool, what: str) -> None:
    if not cond:
        raise SystemExit(f"EXPERIMENT FAILURE: {what}")


def admin(command: str, **fields) -> dict:
    payload = json.dumps(dict(tenant=TENANT, issuer=ISSUER, **fields)).encode()
    done = subprocess.run([ADMIN, command], input=payload, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, check=False)
    return json.loads(done.stdout or b"{}")


def b64(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def payment(amount: int = 125000, recipient: str = "acct-7f3a") -> bytes:
    return json.dumps({"amount_minor": amount, "currency": "EUR", "recipient": recipient,
                       "reference": "inv-" + secrets.token_hex(6)}, separators=(",", ":")).encode()


def signed(client: NativeClient, token: str, body: bytes | None, compact: bool = False) -> dict:
    if body is None:
        return client.call("resource_headers", token=token, method="GET",
                           target=ISSUER + "v3/resource", compact=compact)
    return client.call("resource_headers", token=token, method="POST", target=PAY_TARGET,
                       body_base64=b64(body), compact=compact)


def header_bytes(h: dict) -> int:
    return sum(len(k) + 2 + len(v) + 2 for k, v in h.items())


def login(client: NativeClient, key_id: str) -> dict:
    pkce = client.call("pkce")
    now = int(time.time())
    claims = dict(adapter="mac-fixture-adapter", issuer=ISSUER, tenant=TENANT, subject=SUBJECT,
                  application_id=APP, redirect_uri=REDIRECT, audience=AUDIENCE, policy_ref=POLICY,
                  client_id=key_id, code_challenge=pkce["challenge"],
                  assertion_id=secrets.token_hex(16), issued_at=now - 1, expires_at=now + 90)
    env = dict(os.environ, QAUTH_DEV_TOOLS="1")
    assertion = subprocess.run([TOOLS, "assertion", KEYS_DIR], input=json.dumps(claims).encode(),
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True,
                               env=env).stdout.decode()
    status, body = call("A", "POST", "/v3/authorization-code",
                        body=json.dumps({"assertion": assertion}).encode())
    must(status == 200, "authorization code")
    exchange = client.call("code_exchange", tenant=TENANT, issuer=ISSUER, endpoint=ENDPOINT,
                           code=body["code"], verifier=pkce["verifier"], application_id=APP,
                           redirect_uri=REDIRECT)
    status, issued = call("A", "POST", "/v3/token", body=json.dumps(exchange).encode())
    must(status == 200, "token exchange")
    return issued


def logout(client: NativeClient, refresh: str) -> float:
    req = client.call("logout", tenant=TENANT, issuer=ISSUER, endpoint=ENDPOINT,
                      refresh_token=refresh, application_id=APP)
    status, body = call("A", "POST", "/v3/token", body=json.dumps(req).encode())
    done = time.monotonic()
    must(status == 200 and body.get("revoked") is True, "logout")
    return done


def setup(client: NativeClient) -> str:
    public = client.call("public_keys")
    for cmd, extra in [("create-scope", {}), ("create-subject", {"subject": SUBJECT}),
                       ("create-application", {"application_id": APP}),
                       ("add-redirect", {"application_id": APP, "redirect_uri": REDIRECT,
                                         "audience": AUDIENCE, "policy_ref": POLICY})]:
        reply = admin(cmd, **extra)
        must(reply.get("ok") is True or reply.get("error") == "rejected by database (23505)", cmd)
    proof = client.call("enrollment_proof", tenant=TENANT, issuer=ISSUER, application_id=APP)
    reply = admin("enroll-key", application_id=APP, client=proof["client"], proof=proof["proof"])
    must(reply.get("ok") is True, "enroll client key")
    return public["key_id"]


# ------------------------------------------------------------------ demo

def demo(client: NativeClient, key_id: str) -> None:
    issued = login(client, key_id)
    token = issued["access_token"]
    rows = []

    def row(case: str, status: int, expected: int, body: dict) -> None:
        must(status == expected, f"{case}: got {status}, expected {expected}")
        rows.append({"case": case, "status": status, "expected": expected,
                     "error": body.get("error"), "authorized": body.get("authorized")})

    body = payment()
    h = signed(client, token, body)
    status, reply = call("A", "POST", PAY_PATH, h, body)
    row("authorized payment (full presentation)", status, 200, reply)
    must(reply["payment"]["amount_minor"] == 125000 and reply["synthetic"] is True, "echo")
    status, reply = call("A", "POST", PAY_PATH, h, body)
    row("exact replay, same instance", status, 401, reply)
    status, reply = call("B", "POST", PAY_PATH, h, body)
    row("exact replay, other instance", status, 401, reply)
    original = payment()
    h = signed(client, token, original)
    tampered = original.replace(b"125000", b"925000")
    status, reply = call("A", "POST", PAY_PATH, h, tampered)
    row("modified amount", status, 401, reply)
    tampered = original.replace(b"acct-7f3a", b"acct-evil")
    status, reply = call("A", "POST", PAY_PATH, h, tampered)
    row("modified recipient", status, 401, reply)
    status, reply = call("A", "POST", PAY_PATH, h, original)
    row("unmodified body after tamper attempts (nonce unspent)", status, 200, reply)

    # Stolen token: the attacker has the token but not the client keys.
    with NativeClient(ENGINE, env={k: v for k, v in os.environ.items()
                                   if not k.startswith("QAUTH_CLIENT_")}) as attacker:
        body = payment(recipient="acct-evil")
        stolen = signed(attacker, token, body)
        status, reply = call("A", "POST", PAY_PATH, stolen, body)
        row("stolen token, attacker's own keys", status, 401, reply)
        victim = signed(client, token, body)
        forged = dict(stolen, **{"X-QAuth-Ed25519": victim["X-QAuth-Ed25519"],
                                 "X-QAuth-MLDSA65": victim["X-QAuth-MLDSA65"]})
        status, reply = call("A", "POST", PAY_PATH, forged, body)
        row("stolen token, victim's public keys, attacker's signature", status, 401, reply)

    # Hybrid AND-composition: break either component of a valid proof.
    for label, start, end in [("Ed25519 component zeroed", 25, 89),
                              ("ML-DSA-65 component zeroed", 89, 3398)]:
        body = payment()
        h = signed(client, token, body)
        raw = bytearray(base64.urlsafe_b64decode(h["X-QAuth-Proof"] + "=="))
        raw[start:end] = bytes(end - start)
        status, reply = call("A", "POST", PAY_PATH, dict(h, **{"X-QAuth-Proof": b64(bytes(raw))}),
                             body)
        row(f"proof with {label}", status, 401, reply)
        status, reply = call("A", "POST", PAY_PATH, h, body)
        row(f"same request with intact proof (after {label} attempt)", status, 200, reply)

    # Compact presentation: reference + key ID after a full success on A.
    body = payment()
    h = signed(client, token, body, compact=True)
    status, reply = call("A", "POST", PAY_PATH, h, body)
    row("compact presentation on the instance that verified the token", status, 200, reply)
    body = payment()
    h = signed(client, token, body, compact=True)
    status, reply = call("B", "POST", PAY_PATH, h, body)
    row("compact presentation on an instance without the cached verification", status, 401, reply)
    must(reply.get("error") in ("token_required", "client_key_required"), "presentation miss code")
    full = signed(client, token, body)
    full["X-QAuth-Proof"] = h["X-QAuth-Proof"]
    status, reply = call("B", "POST", PAY_PATH, full, body)
    row("full retry with the same proof after the miss", status, 200, reply)
    status, reply = call("A", "POST", PAY_PATH, full, body)
    row("that proof replayed on the first instance", status, 401, reply)
    body = payment()
    h = signed(client, token, body, compact=True)
    status, reply = call("A", "POST", PAY_PATH, h, payment(amount=1))
    row("compact presentation, modified amount", status, 401, reply)

    # Revocation applies to cached verifications immediately.
    logout(client, issued["refresh_token"])
    for inst in ("A", "B"):
        for compact in (False, True):
            body = payment()
            h = signed(client, token, body, compact=compact)
            status, reply = call(inst, "POST", PAY_PATH, h, body)
            row(f"after logout, instance {inst}, {'compact' if compact else 'full'}",
                status, 401, reply)
    sizes = {"full": header_bytes(signed(client, token, payment())),
             "compact": header_bytes(signed(client, token, payment(), compact=True))}
    note("demo", {"cases": rows, "auth_header_bytes": sizes})


# ------------------------------------------------------------------ distributed replay

def distributed_replay(client: NativeClient, key_id: str, rounds: int = 25) -> None:
    issued = login(client, key_id)
    token = issued["access_token"]
    warm = payment()
    for inst in ("A", "B"):  # cache the verification on both instances
        b = payment()
        must(call(inst, "POST", PAY_PATH, signed(client, token, b), b)[0] == 200, "warm")
    outcome = {}
    for compact in (False, True):
        winners = []
        for _ in range(rounds):
            body = payment()
            h = signed(client, token, body, compact=compact)
            barrier = threading.Barrier(8)

            def fire(i: int) -> int:
                barrier.wait()
                return call("AB"[i % 2], "POST", PAY_PATH, h, body)[0]

            with concurrent.futures.ThreadPoolExecutor(8) as pool:
                statuses = list(pool.map(fire, range(8)))
            must(statuses.count(200) == 1, f"exactly one winner, got {statuses}")
            winners.append(statuses)
        outcome["compact" if compact else "full"] = {
            "rounds": rounds, "copies_per_round": 8, "instances": 2,
            "accepted_per_round": sorted({s.count(200) for s in winners}),
            "other_statuses": sorted({x for s in winners for x in s if x != 200})}
    del warm
    note("distributed_replay", outcome)


# ------------------------------------------------------------------ revocation under load

def revocation_under_load(client: NativeClient, key_id: str) -> None:
    issued = login(client, key_id)
    token = issued["access_token"]
    for inst in ("A", "B"):
        b = payment()
        must(call(inst, "POST", PAY_PATH, signed(client, token, b), b)[0] == 200, "warm")
    pool_size, per_worker = 8, 60
    prepared = []
    for i in range(pool_size * per_worker):
        body = payment()
        prepared.append((("AB"[i % 2]), signed(client, token, body, compact=bool(i % 3 == 0)), body))
    events = []
    lock = threading.Lock()
    start = time.monotonic()

    def worker(w: int) -> None:
        for j in range(per_worker):
            inst, h, body = prepared[w * per_worker + j]
            t0 = time.monotonic()
            status, _ = call(inst, "POST", PAY_PATH, h, body)
            with lock:
                events.append((t0 - start, time.monotonic() - start, status))
            time.sleep(0.004)

    threads = [threading.Thread(target=worker, args=(w,)) for w in range(pool_size)]
    for t in threads:
        t.start()
    time.sleep(0.8)
    revoke_started = time.monotonic() - start
    revoked_at = logout(client, issued["refresh_token"]) - start
    for t in threads:
        t.join()
    accepted_after = [e for e in events if e[2] == 200 and e[0] > revoked_at]
    in_flight = [e for e in events if e[2] == 200 and e[0] <= revoked_at < e[1]]
    refused = sorted(e[1] for e in events if e[2] != 200 and e[1] >= revoked_at)
    must(not accepted_after, f"{len(accepted_after)} requests started after revocation were accepted")
    note("revocation_under_load", {
        "requests": len(events), "accepted": sum(e[2] == 200 for e in events),
        "accepted_started_after_revocation_commit": len(accepted_after),
        "accepted_in_flight_across_revocation": len(in_flight),
        "revocation_request_ms": round((revoked_at - revoke_started) * 1000, 2),
        "first_refusal_after_commit_ms": round((refused[0] - revoked_at) * 1000, 2) if refused else None,
        "statuses": sorted({e[2] for e in events}),
        "mix": "alternating instances A/B, one third compact presentations"})


# ------------------------------------------------------------------ fail closed

def fail_closed(client: NativeClient, key_id: str) -> None:
    data = os.environ.get("QAUTH_RESEARCH_PG_DATA")
    if not data:
        note("fail_closed", {"skipped": "QAUTH_RESEARCH_PG_DATA not set"})
        return
    issued = login(client, key_id)
    token = issued["access_token"]
    for inst in ("A", "B"):
        b = payment()
        must(call(inst, "POST", PAY_PATH, signed(client, token, b), b)[0] == 200, "warm")
    prepared = [(inst, compact, *(lambda b: (signed(client, token, b, compact), b))(payment()))
                for inst in ("A", "B") for compact in (False, True) for _ in range(10)]
    subprocess.run(["pg_ctl", "-D", data, "stop", "-m", "immediate", "-w"], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    statuses = []
    try:
        for inst, compact, h, body in prepared:
            statuses.append(call(inst, "POST", PAY_PATH, h, body)[0])
        ready = [call(i, "GET", "/readyz")[0] for i in ("A", "B")]
    finally:
        opts = os.environ["QAUTH_RESEARCH_PG_OPTS"]
        subprocess.run(["pg_ctl", "-D", data, "-o", opts, "-l", os.environ["QAUTH_RESEARCH_PG_LOG"],
                        "-w", "start"], check=True, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL)
    must(200 not in statuses, "a request was accepted while the database was down")
    recovered = None
    for i in range(60):
        b = payment()
        if call("A", "POST", PAY_PATH, signed(client, token, b), b)[0] == 200:
            recovered = i
            break
        time.sleep(0.25)
    must(recovered is not None, "service did not recover after the database returned")
    note("fail_closed", {"requests_during_outage": len(statuses),
                         "statuses_during_outage": {str(s): statuses.count(s) for s in set(statuses)},
                         "readyz_during_outage": ready, "attempts_until_recovery": recovered + 1})


# ------------------------------------------------------------------ load

def cpu_rss(pid: int) -> tuple[float, int]:
    out = subprocess.run(["ps", "-o", "time=,rss=", "-p", str(pid)], stdout=subprocess.PIPE,
                         check=True, text=True).stdout.split()
    parts = [float(x) for x in out[0].replace("-", ":").split(":")]
    seconds = 0.0
    for p in parts:
        seconds = seconds * 60 + p
    return seconds, int(out[1])


def load(client: NativeClient, key_id: str, n: int, vus: int, repeats: int) -> None:
    issued = login(client, key_id)
    token = issued["access_token"]
    b = payment()
    must(call("A", "POST", PAY_PATH, signed(client, token, b), b)[0] == 200, "warm")
    pid = int(os.environ["QAUTH_RESEARCH_PID_A"])
    engines = [NativeClient(ENGINE) for _ in range(4)]
    runs = []
    try:
        for r in range(repeats):
            for mode in ("full", "compact"):
                def build(i: int) -> dict:
                    body = payment()
                    h = signed(engines[i % 4], token, body, compact=(mode == "compact"))
                    return {"path": PAY_PATH, "headers": dict(h, **{"Content-Type": "application/json"}),
                            "body": body.decode()}
                t0 = time.monotonic()
                with concurrent.futures.ThreadPoolExecutor(4) as pool:
                    batch = list(pool.map(build, range(n)))
                gen = time.monotonic() - t0
                path = OUT / f"load-{mode}-{r}.json"
                path.write_text(json.dumps(batch))
                summary = OUT / f"k6-{mode}-{r}.json"
                cpu0, _ = cpu_rss(pid)
                k6 = subprocess.run(["k6", "run", "--quiet", "--no-usage-report",
                                     "--summary-export", str(summary),
                                     "-e", f"REQUESTS_FILE={path}", "-e", f"VUS={vus}",
                                     "-e", f"BASE=http://127.0.0.1:{PORTS['A']}",
                                     str(Path(__file__).parent / "load.js")],
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                cpu1, rss = cpu_rss(pid)
                path.unlink()
                must(k6.returncode == 0, f"k6 {mode} run {r} failed: {k6.stdout[-2000:]}")
                m = json.loads(summary.read_text())["metrics"]
                d = m["http_req_duration"]
                runs.append({"mode": mode, "repeat": r, "requests": n, "vus": vus,
                             "proof_generation_s": round(gen, 2),
                             "rps": round(m["http_reqs"]["rate"], 1),
                             "latency_ms": {k: round(d[k], 3) for k in
                                            ("min", "med", "avg", "p(90)", "p(95)", "p(99)", "max")},
                             "checks_passed": m["checks"]["passes"],
                             "checks_failed": m["checks"]["fails"],
                             "data_sent_bytes_per_request": round(m["data_sent"]["count"] / n),
                             "server_cpu_ms_per_request": round((cpu1 - cpu0) * 1000 / n, 3),
                             "server_rss_kib_after": rss})
                print(f"[load] {runs[-1]}", flush=True)
    finally:
        for e in engines:
            e.close()
    note("load", runs)


# ------------------------------------------------------------------ key compromise

def key_compromise(client: NativeClient, key_id: str) -> None:
    issued = login(client, key_id)
    token = issued["access_token"]
    for inst in ("A", "B"):
        b = payment()
        must(call(inst, "POST", PAY_PATH, signed(client, token, b), b)[0] == 200, "warm")
    keys_bin = os.environ["QAUTH_FIXTURE_KEYS_BIN"]
    listed = json.loads(subprocess.run([keys_bin, "list"], stdout=subprocess.PIPE, check=True,
                                       text=True).stdout)["keys"]
    active = [k["key_id"] for k in listed if k.get("status") == "signing"]
    must(len(active) >= 1, f"no active issuer key in {listed}")
    retired_at = time.monotonic()
    subprocess.run([keys_bin, "retire", active[0], "--compromised"], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    refused_after = None
    for i in range(80):
        b = payment()
        statuses = [call(inst, "POST", PAY_PATH, signed(client, token, b, compact=True), b)[0]
                    for inst in ("A",)]
        if 200 not in statuses:
            refused_after = time.monotonic() - retired_at
            break
        time.sleep(0.1)
    must(refused_after is not None, "cached verification survived key compromise")
    later = []
    for inst in ("A", "B"):
        for compact in (False, True):
            b = payment()
            later.append(call(inst, "POST", PAY_PATH, signed(client, token, b, compact), b)[0])
    must(200 not in later, "compromised key still accepted")
    note("key_compromise", {"keystore_reload_interval_s": int(os.environ.get(
        "QAUTH_KEYSTORE_RELOAD_SECONDS", "30")), "refused_within_s": round(refused_after, 2),
        "later_statuses_full_and_compact_both_instances": later})


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for inst in ("A", "B"):
        must(call(inst, "GET", "/readyz")[0] == 200, f"instance {inst} ready")
        meta = call(inst, "GET", "/.well-known/qauth-configuration")[1]
        must(meta.get("compact_presentation") is True and meta.get("demo_payments_endpoint"),
             "compact presentation and payments demo enabled")
    with NativeClient(ENGINE) as client:
        key_id = setup(client)
        demo(client, key_id)
        distributed_replay(client, key_id)
        revocation_under_load(client, key_id)
        fail_closed(client, key_id)
        load(client, key_id, n=int(os.environ.get("QAUTH_RESEARCH_LOAD_N", "3000")),
             vus=int(os.environ.get("QAUTH_RESEARCH_LOAD_VUS", "16")),
             repeats=int(os.environ.get("QAUTH_RESEARCH_LOAD_REPEATS", "2")))
        key_compromise(client, key_id)
    RESULTS["environment"] = {"python": sys.version.split()[0], "k6": subprocess.run(
        ["k6", "version"], stdout=subprocess.PIPE, text=True).stdout.strip()}
    (OUT / "results.json").write_text(json.dumps(RESULTS, indent=1, sort_keys=True))
    print("ALL EXPERIMENTS COMPLETED; results:", OUT / "results.json")


if __name__ == "__main__":
    main()
