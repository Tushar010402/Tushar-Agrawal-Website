# QAuth synthetic payments demonstration

**What this is:** a local, reproducible demonstration of QAuth v3 protecting a **synthetic** payment authorization API. No real financial system, identity, credential or money is involved. Every key, user and payment is generated for the run and discarded with it.

**Status:** development demonstration on a developer machine. Not a production service, not certified, and not qualified.

## What it shows

| # | Scenario | Expected | Mechanism |
|---|---|---|---|
| 1 | Authorized payment | 200, payment echoed with `synthetic: true` | Hybrid-signed token, plus a fresh hybrid request proof over method, exact URL, body digest and token digest |
| 2 | Exact replay, same instance | 401 | The proof nonce was consumed in PostgreSQL |
| 3 | Exact replay, **other** instance | 401 | Nonce store shared by every instance, consumed atomically |
| 4 | Amount changed (125000 → 925000) | 401 | Body digest in the signed transcript |
| 5 | Recipient changed (acct-7f3a → acct-evil) | 401 | Same |
| 6 | The unmodified request afterwards | 200 | Failed attempts do not consume the nonce |
| 7 | Stolen token, attacker's own keys | 401 | Token bound to the client's hybrid key ID |
| 8 | Stolen token, victim's public keys, attacker's signature | 401 | Signature check with the bound keys |
| 9 | Proof with the Ed25519 half zeroed | 401 | AND-composition: both halves must verify |
| 10 | Proof with the ML-DSA-65 half zeroed | 401 | Same: no classical-only acceptance |
| 11 | Compact presentation (43-character token reference + key ID) on the instance that verified the token | 200 | Cached immutable verification. Live proof, policy, revocation and replay checks |
| 12 | Compact presentation on an instance that has not seen the token | 401 `token_required` | Never accepted by reference alone |
| 13 | Full retry with the **same** proof | 200 | The miss did not consume the nonce |
| 14 | Compact presentation, modified amount | 401 | Body still bound |
| 15 | After logout: full and compact, both instances | 401 ×4 | Revocation checked per request, cached or not |

The same run also measures:

- an 8-way replay race across two instances;
- revocation during concurrent traffic;
- a database outage, which must fail closed;
- k6 latency and throughput for full against compact presentation;
- issuer-key compromise invalidating cached verifications.

## Architecture

```mermaid
flowchart LR
  subgraph Client["Client device (synthetic)"]
    E["qauth-client-v3 engine<br/>sealed hybrid identity<br/>Ed25519 + ML-DSA-65"]
    D["Driver (Python SDK / k6)"]
    D -- "resource_headers(op)" --> E
  end
  subgraph Edge["Resource servers"]
    A["qauth-http instance A<br/>gate + caches"]
    B["qauth-http instance B<br/>gate + caches"]
  end
  subgraph State["Authoritative state"]
    PG[("PostgreSQL<br/>check_and_consume():<br/>revocation + nonce in one transaction<br/>policies, keys registry, audit chain")]
  end
  KS["Sealed issuer keystore<br/>(KEK-wrapped, reloaded every 1 s)"]
  AD["Identity adapter (test-only signer)"]
  D -- "POST /v3/demo/payments<br/>Authorization: QAuth &lt;token&gt; or QAuth-Ref &lt;ref&gt;<br/>X-QAuth-Proof (hybrid, fresh)<br/>body: synthetic payment" --> A
  D -- "same request (replay)" --> B
  A -- "resource role (EXECUTE only)" --> PG
  B -- "resource role (EXECUTE only)" --> PG
  AD -- "signed identity assertion" --> A
  KS --> A
  KS --> B
```

Per-request gate (identical for full and compact presentation, except step 1):

```mermaid
sequenceDiagram
  participant C as Client
  participant S as qauth-http
  participant DB as PostgreSQL
  C->>S: POST payment + token|ref + hybrid proof
  S->>S: 1. full: verify token (Ed25519 AND ML-DSA-65, decrypt) / ref: cached verification of the identical token
  S->>S: 2. issuer key still in its window (live keyring)
  S->>S: 3. time, tenant, grant, client-key binding
  S->>S: 4. hybrid proof over method, exact URL, SHA-256(body), SHA-256(token), timestamp, nonce
  S->>S: 5. live policy (demo/payments : pay)
  S->>DB: 6. check_and_consume (revocation + nonce, one transaction)
  DB-->>S: accept / deny / error
  S-->>C: 200 only if all six pass; 401/403/503 otherwise
```

## Running it

**Prerequisites:**
- macOS or Linux;
- Rust stable;
- Python 3.9+;
- [k6](https://k6.io);
- PostgreSQL 14 or later client tools;
- a **disposable** local PostgreSQL cluster whose owner role may create databases and roles;
- about 3 GB free disk.

```bash
cd quantum-shield/qauth
QAUTH_RUN_DISPOSABLE_FIXTURE=1 \
QAUTH_RESEARCH_PG_HOST=/path/to/socket-dir QAUTH_RESEARCH_PG_PORT=5432 QAUTH_RESEARCH_PG_OWNER=<owner> \
bash research/experiments/run-e2e.sh
```

**Optional fail-closed experiment.** It stops and restarts the cluster, so use only a throwaway cluster. Add:

```bash
QAUTH_RESEARCH_PG_DATA=/path/to/data QAUTH_RESEARCH_PG_LOG=/path/to/log \
QAUTH_RESEARCH_PG_OPTS="-c listen_addresses=127.0.0.1 -p 5432 -c unix_socket_directories=/path/to/socket-dir"
```

**What the script does:**

1. Builds the release binaries.
2. Creates the database `qauth_research_test` and its runtime roles.
3. Publishes the research policy through the audited control plane.
4. Generates a sealed issuer keystore and a sealed client identity.
5. Starts two instances with `QAUTH_EXPERIMENTAL_COMPACT=1 QAUTH_DEMO_PAYMENTS=1`.
6. Runs `e2e.py`.
7. Verifies the audit hash chain, and checks that the service logs contain no tokens, references or proofs.

Results go to `results.json` in the printed work directory. **Any unexpected status ends the run with `EXPERIMENT FAILURE`.** No check is skipped to reach a pass.

**Smaller demonstration.** To run only the scenario table, start the same environment and call `demo()` from `e2e.py`.

## Presenting it honestly

- Say **"synthetic payments"** and **"development demonstration"**.
- Quote numbers only from `research/BENCHMARK-RESULTS.md`, with its hardware and uncertainty notes.
- Do not describe QAuth as certified, FIPS validated, production-ready or "world first". See `NOVELTY-ASSESSMENT.md` for the claims that can be supported.
- **Before public disclosure:** owner approval, an IP review (`NOVELTY-ASSESSMENT.md` §5) and a name check (namesake `qauth-labs/qauth`).
