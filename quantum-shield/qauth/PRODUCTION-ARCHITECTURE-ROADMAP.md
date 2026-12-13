# QAuth production architecture and engineering roadmap

**Status:** Design proposal / pre-production. **Date:** 2026-12-13.
**Baseline:** master at cc27ccec0b68bcb74b68e7cbd22f3583ff0e2225.
**Scope:** QuantumAuth library, protocol, SDKs, identity service and controlled application migration. This document is not a security certification or a release authorization. No live website change is permitted by this roadmap.

## 1. Product direction and decisions

QAuth should be a standards-informed, crypto-agile authentication and authorization platform with an experimental hybrid post-quantum token profile. It must be useful with existing identity providers, not require customers to abandon OAuth/OIDC. OAuth/OIDC remain the interoperability boundary; QAuth is a separately versioned profile for protected internal or explicitly enrolled clients. Do not claim that conventional JWT/OAuth are inherently insecure, that QAuth defeats every attack, that QAuth is an IETF standard, or that using ML-DSA constitutes FIPS module validation.

Prioritize a correct, testable Rust reference implementation; build one wire format and one security contract across all SDKs. Treat current native Go/TypeScript implementations as experimental/classical until parity is demonstrated. Prefer proven libraries, no new mathematical primitives. Keep Quantum Shield encryption/KEM primitives separate from identity, token validation and policy. A token is not proof that the human was authenticated: use an explicit identity provider and enrollment boundary.

## 2. Target logical architecture

```mermaid
flowchart TD
  C[Web BFF / native client / service] --> E[HTTPS edge: limits, routing]
  E --> A[Authorization and session service]
  A --> I[Identity provider / passkeys / MFA]
  A --> K[Signing and encryption key provider]
  A --> P[(PostgreSQL: tenants, users, clients, grants)]
  A --> R[(Shared replay / session state)]
  C --> G[Resource gateway / SDK middleware]
  G --> V[Unified QAuth validator]
  V --> K
  V --> R
  V --> D[Policy decision engine]
  D --> P
  V --> S[Business service]
  A --> O[Redacted audit / metrics]
  G --> O
```

Start with a modular monolith (Rust service, Axum candidate subject to evaluation, PostgreSQL, Redis-compatible atomic replay store) plus library middleware. Separate control plane (identity/client administration, policy publishing, key lifecycle) from data plane (token validation and resource access). Split services only when performance or isolation measurements justify it. Provide Docker Compose for local integration; staged deployment behind TLS reverse proxy. Database and cache are private network services. No public administrative endpoints without explicit authentication, authorization and audit.

### Responsibilities and trust boundaries

| Component | Contract | Secrets / state |
|---|---|---|
| Identity adapter | Validate external OIDC assertions or local passkey ceremony; verified subject and assurance level | IdP configuration, credential public keys; passwords only if unavoidable, Argon2id with unique salts and calibrated cost |
| Authorization service | Register clients, validate redirect URI, PKCE, state/session, consent; issue and refresh tokens | Signing provider handles, grant state, refresh family |
| QAuth core | Canonical bounded parsing, hybrid signing, authenticated encryption, proof, type checks | No database dependency; injected cryptographic provider/clock |
| Key provider | Generate/import, sign, decrypt, rotate, revoke; publish authenticated public keys | Private signing keys; per-audience/tenant encryption keys |
| Gateway / middleware | Verify complete request before dispatch, enforce audience and tenant | Public issuer keys, authorized decryption handle, replay client |
| Policy decision point | Evaluate authenticated subject, resource, action and trusted context against versioned policy | Tenant policies and relationship data |
| Shared state | Atomic one-time consumption, revocation, refresh reuse detection | Short-lived replay keys, durable session state |
| Observability | Redacted audit trails, metrics, alerting | Event IDs and outcomes, never raw credentials/tokens/keys |
| SDKs | One reference wire contract, secure storage hooks, interoperable proofs | Client private key stays client-side; no issuer secrets |

## 3. Threat model and security invariants

Assume hostile network clients, leaked access/refresh tokens, malicious tenants, compromised browser JavaScript, malicious or misconfigured proxies, concurrency races, dependency compromise, clock skew, malformed binary data, partial cache outages and future quantum-capable adversaries. TLS is required; TLS alone is not the sender-binding mechanism. A compromised endpoint that can legitimately sign or decrypt requests remains a residual risk. Quantum resistance is limited by the weakest relevant cryptographic step, including transport, key distribution, client proofs and identity assertions. Do not imply complete quantum resistance from issuer signatures alone.

Non-negotiable properties:
- No token or proof accepted without a supported fixed profile, exact canonical encoding and authenticated metadata. Bind issuer, tenant, audience, type, client key, validity and all authorization-relevant fields. No unsigned security-critical extensions, algorithm fallback, unknown-version downgrade or cross-profile confusion.
- Require both classical and standardized post-quantum signatures in hybrid profile. Use distinct domain separators and unambiguous, length-delimited transcripts for tokens, request proofs, key IDs and authorization-code proofs. Validate signature/public-key sizes using the selected implementation and known-answer tests.
- Only an authorized issuer can create a token; only the bound client can use it; only explicitly authorized resource servers may decrypt claims. A client must not receive server encryption keys from public metadata.
- Reject expired, premature, wrong-type, wrong-issuer, wrong-audience, wrong-tenant, revoked, replayed or policy-denied requests. Check trusted routing identity and original request bytes at the correct enforcement boundary. Do not trust client-controlled forwarded headers or attributes.
- Validate cryptographic proofs before committing replay state. Replay consumption is atomic across replicas. Keep replay identifiers through the entire acceptance window, including clock skew. Fail closed for protected requests on unavailable required state.
- Authorization decisions are default-deny; explicit policy semantics, deterministic priority/deny rules and tenant isolation must be tested. Policy references do not replace policy version and lifecycle validation.
- No raw tokens, OTPs, refresh secrets, credentials or private keys in logs, metrics, traces, URLs, git, fixtures or crash reports.

## 4. Cryptography and token protocol

### Profiles and key lifecycle

Proposed target profile: Ed25519 AND FIPS 204 ML-DSA-65 for issuer signing and client request proof; XChaCha20-Poly1305 for encrypted payloads; SHA-256 for domain-separated digests, HKDF-SHA-256 where key derivation is needed. FIPS 204 ML-DSA-65 has a 3,309-byte signature; verify actual dependency semantics and sizes against FIPS 204 vectors, not just an algorithm name. The current Dilithium3 implementation is a legacy experimental dependency; replacing it and testing interoperability is a release blocker. Evaluate audited maintained Rust providers, platform support, constant-time behavior, RNG, licensing and key-zeroization before choosing a dependency. Do not claim formal FIPS compliance for this entire suite. If a validated cryptographic module is required, design a separate approved profile and obtain evidence.

Use explicit token envelope versions and profile identifiers; legacy experimental tokens are not accepted by the hardened profile. Every wire/signing change requires a documented compatibility break or an authenticated new version. Pin version/profile in trusted issuer configuration. Candidate envelope: version/type/profile/key IDs and lengths, encrypted claims with nonce/tag, authenticated client/device binding and dual signatures. Authenticate all envelope fields except the signatures themselves with one canonical signature transcript; include appropriate header/binding metadata as AEAD associated data. Specify deterministic CBOR subset (RFC 8949), maximum depths/lengths, reject duplicate fields, trailing bytes and ambiguous encodings. Choose one base64url representation without padding. Golden byte vectors must cover encoding, signature and rejection behavior across SDKs. Do not freeze the final v2 format until cryptographic review.

Issuer signing private keys must stay with the issuer/key provider; use KMS/HSM where provider supports the selected algorithms, otherwise isolated software keystore with envelope encryption and restricted process access. Public key distribution is authenticated and includes key ID, profile, lifecycle status and validity, never decryption keys. Encrypt token claims with a per-tenant/audience key or tightly scoped decryption service. Rotate keys under overlap limited by access token expiry; urgent compromise revokes affected keys, sessions and grants. Record key generation, rotation, retirement and recovery in an audit trail. Client keys are generated locally, non-exportable where platform permits; use OS keychain/keystore or server-side BFF. Do not assume hardware supports ML-DSA. Browser PQ signing without suitable protected keys is a separately risk-assessed profile, not an automatic fallback. Use TLS 1.3; track hybrid key exchange support as a distinct transport decision.

### Claims and session policy

Require subject, tenant, issuer, audience, token type, issued-at/not-before/expiration, unique token and revocation IDs, client binding, session/grant ID, policy ID/version, authentication assurance and minimal required custom claims. Access tokens initially 5–15 min (proposed 10 min), refresh grants 7 days idle and 30 days absolute (configurable), proof freshness initially 60 s with bounded future skew, authorization code 60 s and single use. Current library defaults differ; new defaults must be versioned and migration-tested. Never let refresh/identity/device tokens authorize resource requests. Prefer opaque 256-bit random refresh secrets stored as keyed digests server-side, with transactionally rotated families and reuse detection; if QToken refresh tokens are retained, enforce identical stateful rotation/type/binding rules. Logout revokes grant/family and clears client state. Compromised client keys require re-enrollment.

### Request lifecycle

1. Client enrolls or generates its hybrid key pair; public keys and proof of possession are bound to the authorization transaction. Browser uses a BFF by default; mobile uses system browser and validated app redirect.
2. Authorization request uses registered client ID, exact redirect URI, transaction-specific state and mandatory PKCE S256; OIDC nonce and issuer checks for federated authentication. Authenticate user via IdP/passkey/MFA and collect consent where needed.
3. Return single-use short-lived authorization code. Store code digest, client, redirect, PKCE challenge, tenant, verified subject and key binding. Consume atomically only after validating the request and proof.
4. Issue access token and refresh grant. Include no raw human credentials; return cache-control no-store. Client stores secrets appropriately.
5. Client signs request proof over canonical method, scheme/authority/path/query, required content digest, token hash, timestamp, nonce, profile and intended audience. Use RFC 9421 as canonicalization reference; precisely specify request byte representation across proxies.
6. Gateway validates bounded syntax/version/type, trusted issuer key, both issuer signatures, AEAD and claims, exact audience/tenant, client binding, both proof signatures and freshness, atomic replay consumption, revocation and policy. No partial validation success can reach handler.
7. Refresh validates family, client proof, expiry and binding; rotate in one transaction, revoke family upon confirmed reuse. Session revocation propagates promptly to resource servers. Logs contain only identifiers and decision metadata.

### API surface (proposal)

| Endpoint | Purpose |
|---|---|
| GET /.well-known/oauth-authorization-server | Standards metadata for interoperable facade |
| GET /.well-known/qauth-configuration | QAuth profiles, endpoints and key metadata |
| GET /keys | Public issuer verification keys only |
| GET /authorize | Authorization code request |
| POST /token | Code exchange / refresh / explicitly supported client credentials |
| POST /revoke | Authenticated grant/token revocation |
| POST /introspect | Authorized resource-server status check |
| POST /session/logout | End session, revoke refresh family |
| POST /clients/{id}/keys | Authorized client enrollment/rotation |
| POST /admin/policies | Tenant-scoped policy publication, audit and approval |
| GET /healthz, /readyz | Process/readiness; no secrets or internal diagnostics |

Use 401 for invalid authentication, 403 for valid identity without authorization, 429 for limits, and 503 for unavailable required dependencies. Use stable public error codes with correlation IDs; keep sensitive reasons in restricted internal logs. Never expose a credential-existence oracle. Standard OAuth clients get standards-compliant endpoints/tokens; QAuth clients must explicitly enroll in a QAuth profile.

## 5. Persistence and multi-tenancy

PostgreSQL schema proposal (all tenant-scoped foreign keys and unique constraints):
- tenants, subjects, identity_links, authenticators (public credential data only), clients, redirect_uris, client_keys.
- authorization_codes (digest, challenge, expiry, used_at), grants, sessions, refresh_families, refresh_token_digests (issued/used/revoked_at, parent), revocations (token or grant IDs, effective time, expiry).
- issuer_key_metadata (key handles/status/profile, no plaintext key blobs), policies and immutable policy_versions, relationships, audit_events.
- Transactional outbox for session revocation/policy/key updates. PostgreSQL is durable source of truth; shared cache accelerates lookup. Atomic insert-if-absent replay key scoped to issuer/tenant/client/proof ID with TTL until last possible acceptance. Never silently proceed when replay or required revocation check cannot complete. Subject-wide revocation needs consistent issued-at semantics and propagation.
- Use migration tests, encrypted backups, restore exercises, retention/deletion policies and tenant-isolation tests. Keep personal identifiers out of telemetry.

## 6. Library and repository structure

Retain current Rust crate API only where compatible with security; low-level primitives must be clearly documented as unsafe to use as sole authorization checks. Introduce a high-level validated request result with private construction and a single middleware entry point. Proposed layout (not yet implemented):
```text
quantum-shield/qauth/
  spec/                 protocol, token, proof, policy, threat model
  rust/src/             crypto, token, proof, policy, revocation, validation
  service/              authorization + sessions + metadata
  adapters/             postgres, replay store, key providers, identity adapters
  sdks/                 Python, Go, TypeScript, WASM; common reference core
  conformance/          golden vectors, negative vectors, cross-SDK matrix
  deploy/               local compose, staging configuration, runbooks
  PRODUCTION-ARCHITECTURE-ROADMAP.md
```
Use Python native extension (PyO3/maturin candidate), Go FFI or audited compatible implementation, Node N-API/WASM where supported. Browser BFF is preferred to exposing signing keys to script. Ensure all language integrations reject unsupported profiles rather than substituting classical crypto. Version binaries, API and protocol independently; ship reproducible builds with checksums/SBOM and signed provenance. No packages published until conformance gates pass.

## 7. Implementation roadmap and measurable acceptance gates

| Phase | Deliverable and owner role | Release gate |
|---|---|---|
| P0-A Baseline | Security/core: pin commit, capture build/CI status, mark prototype claims accurately, create isolated branch | Reproducible baseline, no live changes |
| P0-B Envelope | Core: authenticate complete token binding; version migration; strict lengths and parser; negative tests | Mutating each authenticated field rejected, old profile rejected, valid round trip |
| P0-C Primitives | Crypto: replace legacy Dilithium dependency with verified FIPS 204 implementation, hybrid client proof, key lifecycle interfaces | Known-answer and cross-provider tests, both signatures mandatory, no fallback |
| P0-D Enforcement | Core/security: unified validator, mandatory issuance binding, type/issuer/audience/tenant/time checks, policy evaluation | Single entry point; table-driven rejection of all invalid inputs; concurrency tests |
| P1-A State | Backend/SRE: PostgreSQL, shared replay store, rotation and durable revocation, outbox | Multi-replica race/replay tests, restart persistence, fail-closed outage tests |
| P1-B Identity service | Backend: enrollment, IdP/passkey adapter, code + PKCE, session/refresh/revoke endpoints, client registration | End-to-end login/refresh/logout; CSRF, redirect, code reuse, tenant isolation negative tests |
| P1-C SDK parity | SDK: Rust, Python, Go, TypeScript, WASM and CLI alignment | Every supported SDK issues/verifies reference vectors; classical-only code explicitly unsupported for PQ |
| P1-D Operational hardening | SRE/security: key rotation, TLS, secrets, limits, audit and backup/restore | Staging exercise, dependency/security gates, redaction tests, recovery runbooks |
| P2-A Verification | QA/crypto: fuzz parser/proof/crypto/policy, property tests, load and chaos tests, baseline against OAuth/OIDC+DPoP/mTLS | No unexplained regressions, documented p50/p95/p99 and size/memory/CPU, independent review |
| P2-B Pilot | Product/security: opt-in non-production app, SDK integration and migration | Controlled canary, monitoring, rollback, security approval |
| P3 Release | Maintainers: formal versioned spec, package release, support policy, responsible disclosure | All blocking checks pass, independent review findings resolved, explicit owner approval |

Parallelize SDK interface work and service/storage design only after core wire/security contract is reviewed; do not build divergent crypto formats. Track each task with owner, prerequisite, commit, tests, evidence and status. Effort depends on staffing and audit; do not equate roadmap completion with a calendar promise. Suggested staffing: protocol/crypto engineer, Rust core engineer, identity/backend engineer, SDK engineer(s), QA/security engineer, SRE and independent reviewer.

## 8. Verification plan and initial performance budgets

Use cargo test --all-features, cargo fmt/clippy, pinned dependencies, cargo-audit, SBOM/dependency review, fuzz targets, property tests, cross-language test suites and integration tests with real Postgres/cache. Existing CI has advisory jobs and ignored SDK failures; make required release checks fail on errors, pin CI actions and isolate release credentials. CI must never deploy or publish packages from the development branch or draft PR.

Test matrix: valid round-trip; tampered header/ciphertext/binding/signature; unsupported versions/profiles; malformed/truncated/oversized inputs; wrong key/issuer/audience/tenant/type; expiry and skew boundaries; missing/mismatched proof; method/URI/query/body changes; replay at cache/window/replica boundaries; revocation after restart; refresh race/reuse; unauthorized policy/tenant operations; invalid redirect/PKCE; wrong MFA assurance; dependency outage; key rotation and rollback; no secret logging. Include fuzzing corpus, deterministic fixtures with test-only keys and independent review. A test count alone is not a security guarantee.

Proposed staging budgets, to be calibrated with measurements: local complete validation p95 <= 10 ms and p99 <= 25 ms on declared hardware; distributed gateway auth overhead p95 <= 30 ms at target 1,000 requests/s aggregate; 99.9% monthly service availability objective after pilot; revocation propagation p99 <= 5 s; zero accepted replay in concurrency tests. Measure token and proof sizes (hybrid signatures are several KB; test proxy/CDN/header limits and bandwidth). Compare latency, throughput, memory, wire bytes and operational costs against modern OAuth/OIDC with DPoP/mTLS, not only a weak bearer JWT. These are targets, not results. If targets are missed, profile and revise; never weaken security or silently downgrade.

## 9. Deployment, migration and rollback

Build local and staging only; use synthetic identities and data. Gate every PR on reviewed diff and required checks. No production secrets in developer/test environments. Initially keep website's existing admin flow independent. Separately remediate website credential handling, authorization and session issues before any production use; validate whether documented examples were ever deployed and rotate credentials if necessary. Do not expose credentials in commit messages/issues. Pilot QAuth on a new isolated service and use an explicitly configured resource audience. Existing experimental QTokens must be reissued after incompatible wire/security changes; no permissive fallback. Deployment owner must approve canary, rollback and key rotation. Rollback must not re-enable rejected insecure profiles; restore last verified compatible version or deny QAuth access and require reauthentication. Publish migration notes, security contact, SBOM, tested versions and limitations. Independent cryptographic review is a required gate, not replaced by automated tests.

## 10. Evidence and standards

Current baseline: Rust modules in rust/src/{crypto,token,proof,policy,revocation}.rs, complete_flow example, SDK sources, spec/QAUTH-CORE.md, spec/QTOKEN-FORMAT.md and INTEGRATION.md. Distinguish source inspection from executed tests, validated conformance, audited security and deployed behavior. Security-sensitive details should follow the repository's responsible disclosure process, not public exploit recipes.

References:
- NIST FIPS 204 (ML-DSA): https://csrc.nist.gov/pubs/fips/204/final
- OAuth security best current practice: https://www.rfc-editor.org/rfc/rfc9700
- PKCE: https://www.rfc-editor.org/rfc/rfc7636
- DPoP: https://www.rfc-editor.org/rfc/rfc9449
- HTTP Message Signatures: https://www.rfc-editor.org/rfc/rfc9421
- CBOR: https://www.rfc-editor.org/rfc/rfc8949
- JWT security best practices: https://www.rfc-editor.org/rfc/rfc8725
- OAuth metadata: https://www.rfc-editor.org/rfc/rfc8414
- OpenID Connect Core: https://openid.net/specs/openid-connect-core-1_0.html

## 11. First implementation increment

Begin P0-B on this isolated branch: introduce an incompatible hardened token envelope version, include all binding fields in authenticated signature and encryption transcripts, ensure strict parsing and add regression tests. Do not call this the final standardized profile: P0-C and P0-D remain mandatory. Update draft spec/version notes alongside the code; verify CI before review. No merge, release or deployment without explicit approval.
