# Experimental OIDC identity adapter (migration 0008)

Status: experimental, development-run evidence only (see HANDOFF.md ledger). Not independently reviewed. Keycloak integration: harness written, not yet executed.

## Purpose and trust boundary

`qauth-oidc-adapter` (feature `oidc-adapter`) is the browser-facing backend-for-frontend that authenticates a person at an external OpenID Connect provider and hands the verified subject to the QAuth issuer.

**What it holds and does not hold:**
- It holds only the **adapter** hybrid signing key, a 32-byte session secret and an EXECUTE-only database login (`qauth_adapter_runtime`).
- It never holds issuer keys and never mints QAuth tokens.
- Its only path into the issuer is the existing signed identity handoff (`/v3/authorization-code`, purpose-separated, pinned adapter key, one-time assertion ID).

**Provider independence:**
- Nothing is vendor-specific: any provider with discovery, the authorization-code flow, PKCE S256 and asymmetric ID-token signatures works through configuration.
- Self-hosted Keycloak is the reference development and integration provider (`deploy/keycloak/`).

**Deployment:** loopback bind, behind the TLS reverse proxy. Its public origin (`QAUTH_ADAPTER_PUBLIC_URL`) must be HTTPS.

## Flow

1. **Optional: device enrollment.** The client calls `POST /v3/enrollment-requests` with `{application_id, client:{ed25519,mldsa65}, proof}`.
   - The proof is the hybrid key-enrollment proof of possession (`QAuth/key-enrollment/v3`, ±60 s).
   - The adapter verifies it and stores a single-use ticket (digest only, 10 min). The proof's nonce is unique per key and is refused below the retention watermark.
   - Only keys not yet registered qualify.
   - The key is **not** enrolled yet.
2. **`GET /v3/login`.** Parameters: `application_id`, `redirect_uri`, `audience`, `policy_ref`, `client_id` (key ID hex), `code_challenge` (QAuth PKCE S256), `state` (the application's, 1–512 printable ASCII), optional `code_challenge_method=S256` and `enrollment_ticket`.
   - `adapter_begin` refuses unless the exact registration, application and scope are active, and the key is either enrolled for the application or covered by a valid ticket for that key.
   - **On refusal the adapter shows a generic page and never redirects**, so no open redirect is possible.
   - On success it creates a random 256-bit browser handle and sets `__Host-qauth_tx=<handle>; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=600`. The database stores only `SHA-256("QAuth/oidc-adapter/handle/v1\0" ‖ handle)`.
   - It then redirects to the provider with `state`, `nonce` and a PKCE S256 verifier, each `HMAC-SHA-256(secret, "QAuth/oidc-adapter/<label>/v1\0" ‖ handle)`, plus optional `max_age` and `acr_values`.
3. **`GET /v3/oidc/callback`.**
   - Exactly one canonical cookie is required. The returned `state` must equal the value derived for that cookie (constant-time compare). Otherwise the generic page is shown and nothing changes (login-CSRF protection).
   - A provider `error` returns `error=access_denied` to the registered redirect.
   - Otherwise the adapter exchanges the code with its PKCE verifier and verifies the ID token with `openidconnect`: discovery issuer match; JWKS signature with an explicit asymmetric allow-list (default `RS256,PS256,ES256,EdDSA`; HMAC and `none` refused); audience/azp; expiry; nonce; `at_hash`; `auth_time` when `max_age` is set; `acr` when `acr_values` is set.
   - If verification fails with the current keys, discovery and JWKS are refreshed once (at most every 30 s) for provider key rotation. Any other failure returns `access_denied`.
4. **Subject mapping.** `oidc:` + hex `SHA-256("QAuth/oidc-subject/v1\0" ‖ len32(issuer) ‖ issuer ‖ len32(sub) ‖ sub)`. It is stable per provider, distinct across providers, and keeps no raw IdP identifier in QAuth tokens.
   - **Pre-registration (default):** `qauth-admin create-oidc-subject`.
   - **`QAUTH_SUBJECT_PROVISIONING=jit`:** the subject is created and audited (`provision_subject`).
   - Unknown or withdrawn subjects end the transaction with `access_denied`.
5. **Consent.**
   - If consent for the exact (subject, application, audience, policy) is remembered **and no new device key is being enrolled**, the adapter continues directly.
   - Otherwise `GET /v3/consent` renders a server-side page with HTML-escaped values and a CSRF token derived from the handle. Its CSP is `default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self' <redirect origin>`, because browsers apply `form-action` to the redirect that follows the POST.
   - `POST /v3/consent` requires the cookie, an exact CSRF token, an `Origin` (if present) equal to the public origin, and `Sec-Fetch-Site` not `cross-site`.
   - Approval records consent (`grant_consent`) and, with a ticket, enrolls the key (`self_enroll_client_key`), both audited. Denial is audited (`deny_consent`).
6. **Issuance.**
   - The adapter signs the identity assertion: subject; client key ID; QAuth `code_challenge`; registration; 60 s lifetime; random assertion ID.
   - It posts the assertion to the issuer's code endpoint and redirects (303) to the registered `redirect_uri` with `code`, the application's `state` and `iss` (RFC 9207), clearing the cookie.
   - The application exchanges the code at `/v3/token` with its PKCE verifier and hybrid proof, exactly as before.

**Transaction rules.** Each transaction advances exactly once (`login` → `consent` → `done` | `failed`), under a row lock. Expired or reused transactions are refused at every step. Expired transactions and tickets are purged by the shared retention job under the same watermark and clock rules.

## Operations

| Interface | Detail |
|---|---|
| `qauth-admin` | `create-oidc-subject {oidc_issuer, oidc_subject}`; `withdraw-consent` (also revokes the subject's grants for that registration) |
| Routes | `/healthz`, `/readyz` (database and schema), JSON 404/405, rate limit with `Retry-After`, bounded workers, graceful shutdown |
| Settings | See `deploy/keycloak/README.md` |
| Toolchain | The `oidc-adapter` feature raises the MSRV to 1.88 (`openidconnect` 4.1) |

## Not implemented (tracked in HANDOFF.md)

- **Back-channel logout:** OIDC back-channel/front-channel logout from the provider, and provider session termination on QAuth logout.
- **Multiple providers:** one provider per adapter instance; run several instances behind different public origins.
- **Assurance in tokens:** acr/amr are enforced at the adapter but not carried in the identity assertion or tokens (that would be a v3 format change).
- **Passkeys and branding:** no passkey/WebAuthn ceremony of its own, and no localization or branding of the consent page.

## Evidence (development run, 2026-12-14, PostgreSQL 14, mock provider; not qualification)

**`tests/postgres_adapter.rs` passes.** It covers:
- the role boundary;
- refusals of unregistered redirects, unenrolled keys, bad state and handle reuse;
- one-time consent and login;
- the unknown-subject refusal versus just-in-time provisioning;
- denial;
- expiry;
- tickets: proof binding, enrolled keys refused, key mismatch, consumption, and **a new device always prompting despite remembered consent**;
- consent withdrawal revoking grants;
- audit without subject identifiers;
- retention.

**`deploy/oidc_smoke.py` passes** against `qauth-http` and the test-only mock provider. It checks:
- the enrollment ticket, and that a replayed enrollment proof is refused;
- refusals without a redirect (unregistered redirect, unenrolled key);
- cookie attributes;
- callbacks without a cookie, with a tampered state, or replayed, all refused;
- consent-page CSP;
- wrong CSRF token and cross-site origin refused;
- approval returning `code`, `state` and `iss`, then the token exchange and the protected resource;
- that a consumed ticket is refused;
- remembered consent;
- seven faulty-provider modes (wrong nonce, audience or issuer; expired; bad signature; no ID token; provider denial), each ending in `access_denied` with no code;
- consent denial.

**Found by the end-to-end run and fixed:** remembered consent previously skipped the prompt when a new device key was being enrolled.
