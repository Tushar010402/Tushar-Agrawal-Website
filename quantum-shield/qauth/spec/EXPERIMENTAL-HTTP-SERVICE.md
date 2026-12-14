# Experimental native HTTP service

Build qauth-http with the http-service feature. It binds only a loopback address and expects a trusted TLS reverse proxy. This is a reference integration, not a public OAuth/OIDC server. Never expose the internal HTTP listener directly or allow untrusted local processes to bypass the edge. The edge must enforce request limits, TLS, trusted routing, rate limits, no secret request logs, timeouts and header size budgets. Configure exact HTTPS issuer/token/resource endpoints. Resource policy context is a fixed server-owned demo route; do not allow the client to choose resource/action. The fixed endpoint does not accept query parameters or a body.

- POST /v3/authorization-code: strict JSON {"assertion":"..."} from the signed identity adapter, not browser credentials. Assertion replay is checked atomically with code creation.
- POST /v3/token: JSON grant_type authorization_code, refresh_token or logout, exact fields for that operation; includes client {ed25519,mldsa65} and hybrid proof. Code exchange fields: code, verifier, application_id, redirect_uri. Refresh/logout fields: refresh_token, application_id. Refresh and logout share the token endpoint but have distinct signed purposes.
- GET /v3/resource: Authorization: QAuth <token>, X-QAuth-Proof, X-QAuth-Ed25519 and X-QAuth-MLDSA65. Exact configured URL signed, no body.
- GET /.well-known/qauth-configuration: public verification keys only, no symmetric key.
- GET /healthz: liveness only; dependency failures deny protected operations.
- GET /readyz: readiness. 200 only if both the issuance and resource roles can reach the authoritative writer and the schema includes migrations through 0007; otherwise 503. Not rate limited; uses a worker slot.
- Any other path: JSON 404. A known path with the wrong method: JSON 405. Every response carries `Cache-Control: no-store`, `Pragma: no-cache`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `X-Frame-Options: DENY` and `Content-Security-Policy: default-src 'none'; frame-ancestors 'none'`.

Environment: QAUTH_TENANT, QAUTH_ISSUER (canonical HTTPS origin ending /), QAUTH_TOKEN_ENDPOINT (same origin /v3/token), QAUTH_RESOURCE_ENDPOINT (/v3/resource), QAUTH_AUDIENCE, QAUTH_IDENTITY_ADAPTER, QAUTH_SIGNING_KEY_FILE, QAUTH_ENCRYPTION_KEY_FILE, QAUTH_ADAPTER_PUBLIC_KEY_FILE, QAUTH_POLICY_FILE, QAUTH_ISSUANCE_DATABASE_URL, QAUTH_RESOURCE_DATABASE_URL, optional QAUTH_BIND. Signing JSON includes ed25519 and mldsa65 public keys plus ed25519_secret and mldsa65_secret; raw key components unpadded base64url. Encryption file is 32 random bytes encoded base64url. Private files must be mode 0600 on Unix. Adapter key file has only public keys, separate from issuer. Secrets must come from a protected environment or secret manager; do not commit them. PostgreSQL uses verified native TLS with SSL required by default. For an isolated Mac database only, QAUTH_DEV_DB_NO_TLS=1 permits numeric loopback hosts, never a remote host. Do not run resource connections as database owner. ### Runtime limits (2026-12-14)

| Setting | Default | Bounds | Effect |
|---|---|---|---|
| `QAUTH_MAX_BLOCKING` | 16 | 1–256 | Concurrent database jobs. Further requests get 503 `busy` immediately (no queue). Also the per-role pool size |
| `QAUTH_RATE_LIMIT_RPS` / `QAUTH_RATE_LIMIT_BURST` | 200 / 400 | 1–100000 / 1–1000000 | Global token bucket over the `/v3/*` routes; 429 with `Retry-After: 1` |
| `QAUTH_REQUEST_DEADLINE_MS` | 15000 | 1000–60000 | Per-request deadline; on expiry 503. The worker keeps its slot until the job ends; statements are bounded by `statement_timeout` (5 s) and `lock_timeout` (3 s) |
| `QAUTH_DB_IDLE_SECONDS` | 60 | 1–3600 | Idle pooled connections older than this are closed, not reused |

Out-of-bounds or unparsable values refuse startup. The rate limit is global because only the TLS proxy knows the real client address: per-client and per-credential limits, slow-client protection and header-size budgets remain the edge's job.

**Connection pool.** There is one pool per database role (issuance, resource), opened with verified TLS via `postgres_state::connect_authoritative`.
- After an operation, a connection is returned unless the operation failed at the database layer. Denials end with their transaction already rolled back, so they keep the connection; this means bad requests cannot force a reconnect each.
- Before reuse, a connection idle for more than 1 s is probed (`is_valid`), so a database restart costs at most one fail-closed 503 per connection that was used within the last second.
- Failed operations are never retried: a token exchange may have committed.

**Shutdown.** SIGTERM or Ctrl-C stops accepting new connections, lets in-flight requests finish, then closes pooled connections on a blocking thread.

Development evidence (local, PostgreSQL 14, not qualification), from the live checks:
- two full fixture flows used one connection per role;
- with 1 rps and burst 2, requests returned 401, 401, 429, 429 with `Retry-After: 1`;
- `rps=0` refused startup;
- SIGTERM exited 0;
- `/readyz` went 503 with the database stopped, and 200 again by the second call after restart, when a full flow also passed.

Benchmarks and load/soak qualification have not been run.

The server accepts pre-authenticated signed handoff only. Real IdP integration, consent UI, transaction state, provider lifecycle and enrollment approval are the adapter's responsibility. This first service uses software keys and a single configured tenant and issuer; production KMS/HSM, key rotation and multiple tenants need additional integration. No live deployment exists. See HANDOFF.md for which builds and tests have actually been run.
