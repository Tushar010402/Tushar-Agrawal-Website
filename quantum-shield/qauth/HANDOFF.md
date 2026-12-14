# QAuth — master engineering handoff

**Owner:** Tushar Agrawal  
**Updated:** 2026-12-14 (R1 + R2 GPU research handoff)  
**Repository:** https://github.com/Tushar010402/Tushar-Agrawal-Website  
**Development branch:** qauth/security-hardening-20261213  
**Draft PR:** https://github.com/Tushar010402/Tushar-Agrawal-Website/pull/1  
**Master baseline:** cc27ccec0b68bcb74b68e7cbd22f3583ff0e2225  
**Implementation snapshot:** b87acf7d039d1bfbf31aa51c222402796f11d984  
**Snapshot count:** 18 commits ahead of master, 45 changed files. Subsequent handoff/development commits will change these counts.

## 0. Status at a glance (2026-12-14)

**Development candidate, source-complete for the planned scope. Not qualified. Not released.** Stages 1–11 (ledger, §9) delivered:
- bounded retention;
- operator control plane and audit;
- HTTP hardening;
- the canonical v3 spec and published vectors;
- the provider-independent OIDC adapter (Keycloak reference);
- versioned policies;
- issuer key lifecycle;
- SDK contract, persistent client identity and packaging;
- audit chain, monitoring, disaster recovery and deployment templates;
- verification infrastructure;
- legacy fencing and release documents.

Everything was executed in development runs on the owner's Mac (PostgreSQL 14, no Docker) except what §6 marks as not run.

**Research sprint R2 (2026-12-14), the security-innovation brief.** Start with `research/security-innovation/MASTER-PLAN.md` and `RESEARCH-LEDGER.md`. Public, committed results:
- **Formal model executed** (owner-requested). TLC on `research/formal`: safe config explores 144,896 distinct states with no error; three negative controls each fail on their target property. Evidence: `research/security-innovation/RAW-EVIDENCE/formal/`.
- **ML-DSA conformance gap closed** (`research/security-innovation/CRYPTOGRAPHIC-CONFORMANCE.md`): RustCrypto `ml-dsa` 0.1.3 and libcrux 0.0.13 pass the full NIST ACVP ML-DSA-65 battery (keyGen, sigGen internal+external, sigVer); PQClean (current provider) passes the empty-context vectors it can run and interoperates 9/9. Either maintained crate is a candidate full-ACVP-testable provider; switch needs owner sign-off.
- **Separability concern resolved** via the standardized RFC 10073 composite (`COMPROMISE-RESILIENCE.md`): byte-exact verifier conformance to the official LAMPS vector; the composite's ML-DSA half is non-separable to a generic verifier, at zero size cost. Plus a single-component compromise matrix (P1 key compartmentalization, P2 asymmetric PoP contains a compromised resource server).

**Research sprint R3 (2026-12-14, Session A — Mac), the transaction-authorization brief.** Status only; design and results are in the owner's **local-only** workspace (no git remote), per instruction, since this repo is public.
- A **compromise-resilient transaction authorization engine** is built and tested locally: canonical transaction intent cryptographically bound (operation, amount, currency, recipient, expiry, tenant), hybrid multi-party approval across **distinct trust domains** with separation of duties, three **non-downgradable** security profiles (session / asymmetric / critical-PQ), and an **exactly-once** synthetic ledger (idempotency keys + atomic business effect) with an outbox for at-least-once external delivery.
- **Success criterion A met:** no duplicate ledger effects across **40,000 concurrent/retried operations** (10,000 idempotency keys × 4), all ledger invariants intact, approve/revoke race consistent, crash-before-commit leaves nothing. 23 engine self-tests pass.
- Separation of session authority from critical-transaction authority is enforced and tested (criterion C); single-domain approval compromise cannot authorize a critical transaction (criterion B).
- An **independent-verification contract** is prepared for the other session (Session B) to challenge the engine. Construction, sizes and detailed results stay local-only pending the owner's IP/disclosure decision.
- Preserved R1/R2 work regression-tested green at R3 start, including the other session's migration 0012 (issuer-key compromise in the atomic gate).

**R3 S4/S9 resolution (2026-12-14, Session A).** Session B's independent verification of the transaction engine found two release-blocking defects — a deactivated approver could still authorize, and an expired intent could still execute, both in the check-to-commit window. Session A fixed both with the mechanisms the TLA+ window model validates: the approver validity re-check moved inside the transaction under a `FOR SHARE` row lock (mutable state), and the expiry predicate moved into the writing statement evaluated against the database clock (the clock cannot be locked); `committed_at_ms` is now the database clock, and `revoke()` takes the per-key advisory lock. Session B's unchanged harness now reports 4 held / 0 violated; the engine self-tests, the 40,000-op exactly-once experiment, and the window regression all pass; `research/formal/QAuthTxnWindow` `TW-full-fix` passes while `TW-asis` reproduces the defects. Construction and detailed results stay local-only; **success is not claimed until Session B independently re-verifies all 12 properties** against the corrected implementation.

**R2 disclosure split:** this repo is **public**. Tracks C (compact session authentication) and B/D (transaction engine) are potentially patentable and are being developed in an owner **local-only** workspace (no remote), per the owner's instruction; the public branch records only their status.

**Research sprint R1 (2026-12-14), the post-quantum authentication research brief.** Start with `research/FINAL-RESEARCH-REPORT.md`.

Delivered:
- prior-art survey with 76 citations;
- competitive matrix over 14 reference profiles;
- reproduced baseline;
- opt-in **compact presentation** (`spec/EXPERIMENTAL-COMPACT-PRESENTATION.md`);
- synthetic payments demo route;
- two-instance end-to-end harness (`research/experiments/run-e2e.sh`);
- TLA+ model (`research/formal`, **not yet run**: TLC execution was refused by the session permission policy);
- threat model, novelty assessment, paper draft, demo guide, launch readiness.

Measured advantage (development hardware, heavy background load):
- **−61% to −62% per-request authentication bytes** against full v3 (HTTP/1.1 and default HTTP/2), and −53% against a hybrid HTTP Message Signatures reference, with every per-request check retained;
- **no p95 latency gain end to end** and **no gain on HTTP/2 with a 64 KiB HPACK table**;
- the CPU gain comes mostly from caching, which the alternatives can also adopt.

The distributed experiments all passed: replay races, tampering, stolen tokens, single-component proofs, revocation under load, database outage and key compromise. **Before any public disclosure:** owner approval, patent review and a name check (namesake `qauth-labs/qauth`).

**Blocked on the owner or external dependencies:**
1. **GitHub billing lock:** CI never starts.
2. **Formal Mac qualification:** `deploy/mac-validation.sh`, including the Keycloak stage. Needs Docker and about 8 GB of free disk.
3. **KMS/HSM provider choice:** for the key wrapper.
4. **ML-DSA provider decision:** pqcrypto-mldsa cannot run ACVP keyGen/sigGen vectors.
5. **Independent cryptographic review.**
6. **Approval to merge, deploy or publish.** `scripts/release.sh` refuses to run.

**Open engineering items that need infrastructure or decisions** (listed under §6): cargo-fuzz campaigns (nightly), HTTP load test with p95/p99 against OAuth/OIDC+DPoP/mTLS, restore drill, os-keychain backend execution, OIDC back-channel logout, multiple providers per adapter, per-audience encryption keys, hardware-backed client keys, wheels/FFI packaging, signed provenance/SPDX, template validation (nginx/systemd/promtool).

### R2 — separate GPU research session (owner-authorized 2026-12-14)

The owner verified SSH access from the Mac using `ssh qauth-gpu`. Start with [GPU-RESEARCH-HANDOFF.md](GPU-RESEARCH-HANDOFF.md) for resource inventory, isolation, bounded local Qwen inference, formal validation, compromise-resilient transactions, compact PQ sessions and lattice analysis. This is a distinct research session; preserve existing LiquorPro workloads and coordinate with the other QAuth session. No endpoint, password or private key belongs in this public repository. Existing release gates remain binding.

**R2-GPU status (2026-12-14, branch `qauth/r2-key-compromise-gate`, worktree separate from the other session's).**
- **Host:** a container with 16 vCPU (cgroup), 32 GiB RAM, a 96 GB Blackwell GPU (compute capability 12.0), CUDA 12.6 `nvcc`, Java 21 and Python 3.12. It has no git, Rust, PostgreSQL or tmux. A private workspace (mode 0700) was created in the remote home. Only plain Python jobs ran there, bounded to ≤ 5 cores at nice 10.
- **Toolchain:** user-level rustc 1.100.1, PostgreSQL 16.10 (micromamba) and TLC were installed in the private workspace after the owner approved the install. It was first refused by the session permission policy.
- **GPU and Qwen:** local Qwen weights exist (Qwen3-VL 4B and 32B, Qwen3.5-27B FP8), but LiquorPro's own vLLM job held about 83 of 98 GB. No Qwen inference was started, to preserve that workload; no GPU result is claimed.
- **Result R2-F1 (key-compromise propagation):** model/implementation mismatch confirmed and fixed. See `research/formal/KEY-PROPAGATION.md`: migration 0012 `authorize_request_keyed`, TLC and an independent checker agree, and an e2e A/B at a 3600 s reload interval (refused in 0.2 s with the fix; still accepted after 8 s without it).
- **Linux / PostgreSQL 16 development run (d4ea481), after the owner approved user-level tools on the host:** all 8 PostgreSQL integration suites pass on PG16, the first PG16 run of this branch; lib tests 54, vectors 5, property tests 11. TLC on Linux (Java 21) matches the Mac run exactly. The TLC-versus-`qmc.py` generated-count gap is fully explained (TLC double-counts disjunctive guard branches). Clippy was not run there (component not installed). Evidence: `research/security-innovation/RAW-EVIDENCE/linux-dev-run/`.
- Also fixed: a SIGTERM shutdown panic in `qauth-http` and `qauth-oidc-adapter`. Background tasks held strong `Arc`s, so pooled synchronous clients were dropped inside the runtime and the process aborted with exit 134.

**R3 mathematical track (2026-12-14, same branch).** Session B owns mathematical research and independent verification; the private transaction-authorization engine and compact session work belong to the other session and are not duplicated here. Full writeups: `research/lattice/LATTICE-FOUNDATIONS.md` and `research/lattice/VERIFICATION-AMORTISATION.md`; raw outputs in `research/security-innovation/RAW-EVIDENCE/lattice/`.
- **Estimator validated first.** An independent primal-uSVP core-SVP estimator reproduces Kyber round-3 Table 4 and the Dilithium round-3 LWE (GSA) row within one bit on all six parameter sets. The MSIS side is deliberately not reimplemented: Dilithium Appendix C.3 uses a zone-based ℓ∞ model, and a naive ℓ2 relaxation produced a nonsense result that was discarded rather than reported.
- **"Higher dimension" is not an improvement, measured rather than asserted.** At fixed total dimension, every polynomial-degree × module-rank split gives an *identical* estimate, so raising the ring degree buys exactly zero bits under best-known attacks. The modulus is the dominant lever and moves both axes together (dimension 768: log q 23 → 9 raises the estimate 79 → 238 bits *and* shrinks the public key 2240 → 896 bytes). Noise has diminishing returns and spends the decryption-failure budget.
- **The standardised ML-KEM sets are already optimal here.** An exact decryption-failure model (validated to within 3–4.7 bits of all three published Kyber values, optimistic, so applied with an 8-bit margin) was needed before any frontier meant anything: without it, a naive frontier "beats" every standardised set, which is an artefact. With it, ML-KEM-768 and ML-KEM-1024 are the minimum-byte points among 512 candidates under the designers' own δ < 2^-160 target. **Hypotheses HA1 and HA2 are rejected on evidence; no parameter change is proposed for QAuth.**
- **Empirical check of the cost model:** fplll BKZ on random q-ary lattices (dimensions 90–150) matches the asymptotic δ(β) to within 0.2% at β = 50–60 and shows it is non-monotonic and invalid below β ≈ 50. These are toy block sizes; this says nothing about standardised parameters and is not presented as if it did.
- **Verification measurement that bears on an open decision (§0 item 4).** Caching the decoded ML-DSA-65 verifying key removes **58%** of verification CPU — a known technique the Dilithium spec itself notes. But PQClean uncached (28.65 µs) still beats RustCrypto cached (37.34 µs) by 1.30× and libcrux by 1.65×, so **moving to a provider with full ACVP self-testability would cost roughly 30% of verification throughput**. QAuth itself gains little either way, because the compact presentation already caches the entire verification. Three pinned sessions, interleaved, session spread ≤ 0.01 on every ratio. Development evidence, not qualification.
- GPU still untouched: the host GPU was fully occupied by the unrelated production workload for the whole session, and none of these experiments is GPU-shaped (microsecond estimator sweeps, kilobyte convolutions, sequential BKZ). No GPU result is claimed.
**Consolidated report:** `research/CONSOLIDATED-SECURITY-REPORT.md` is the single entry point for every verified finding across R1–R3, at its evidence level, with the corrections, the preserved negative results and the current readiness gates. Sprint records remain where they are.

**Owner research decisions (2026-12-14), now binding on this session.**
1. **ML-DSA provider: PQClean is retained** in the reference implementation. RustCrypto and libcrux stay experimental candidates. No unconditional switch. The measured cost of switching (about 30% of verification throughput, `research/lattice/VERIFICATION-AMORTISATION.md`) is what this decision is based on; the ACVP self-testability gap those two close is recorded, not traded away.
2. **GPU and local Qwen only when verified safe capacity is available.** LiquorPro stays protected; CPU research continues otherwise. No GPU job has been run from this session to date.
3. **The lattice parameter-tuning track is closed.** HA1 and HA2 are rejected; negative results and raw evidence are preserved in `research/lattice/` and `research/security-innovation/RAW-EVIDENCE/lattice/`. No further blind parameter sweeps.
4. **Mathematical claims are to be stated as estimator output, not as security guarantees.** One overstatement was found on review and corrected in place with the retraction left visible (see the correction note in `LATTICE-FOUNDATIONS.md` §4 and the ledger); `LATTICE-FOUNDATIONS.md` §0 now states what the cost model does and does not establish.
5. **Session A's S4/S9 fixes are to be independently re-validated** when the corrected implementation is available. The harness that found them re-runs unchanged and its two controls must also still pass.
6. Standards-preserving optimisations are investigated only where a credible mathematical hypothesis and a strong comparison baseline exist.
7. Priority order: compromise-resilient transaction authorization, formal verification and practical security improvements ahead of further lattice work.

- **Independent verification of the other session's engine: done, and it found defects.** Session A's independent-verification contract became available during this session and Session B executed it against a separate disposable database, without modifying the engine. **Two of the twelve claimed security properties did not hold**, each demonstrated with a working counterexample plus a control showing the result is not a harness artefact. Both have the same root cause — authorization checks are evaluated before the transaction and the lock is taken, and nothing is re-validated before the effect commits, so a window that an attacker can widen separates the decision from its effect. This is the same class as R2-F1 (issuer-key compromise honoured late), and migration 0012's pattern is the recommended fix: re-check the cheap mutable facts inside the transaction with `FOR SHARE`, and take time from the database rather than a process clock. Findings, counterexamples, a reproducible harness and the fix recommendation are in the owner's **local-only** workspace, per the IP/disclosure instruction; nothing about the engine's construction is published here.

## 1. Mission and owner instructions

Continue the existing experimental v3 QAuth implementation into a hardened, interoperable authentication and authorization platform. Do not rebuild existing work from scratch. Use the production architecture roadmap and this handoff as the shared source of truth for Claude Code, Codex and other contributors.

Owner's requested sequence: complete remaining development on the existing isolated branch first, then perform formal build, integration, conformance, benchmark and security qualification on the Mac. Do not confuse written source or tests with successful execution. Development completion still requires source-level review and addressing critical known defects; verification failures are not waived. Formal testing is deferred until the owner initiates it. When told to test on Mac, use the existing disposable harness and retain evidence.

The owner authorizes continuing development on this branch. Do not merge into master, deploy, publish packages, touch live website services, access/rotate production credentials or change unrelated projects without separate explicit permission. Preserve unrelated local changes; no force pushes or destructive Git commands. This repository is public: never publish credentials, private keys, raw tokens, assertions, real personal data or exploit recipes. The original website FastAPI/JWT administration flow and independent Quantum Shield library are outside this branch's implementation scope.

## 2. Resume from current branch

If starting a new checkout on Mac:

```bash
mkdir -p "$HOME/Projects"
cd "$HOME/Projects"
git clone --branch qauth/security-hardening-20261213 \
  https://github.com/Tushar010402/Tushar-Agrawal-Website.git QAuth-development
cd QAuth-development
git status --short --branch
git log -8 --oneline
git fetch origin master
git diff --stat cc27ccec0b68bcb74b68e7cbd22f3583ff0e2225...HEAD
cd quantum-shield/qauth
```

If checkout exists, inspect the remote, status and branch, preserve local edits, fetch and fast-forward only if safe. Prefer a separate worktree from the live website. The snapshot SHA is evidence, not an instruction to reset. Check actual current HEAD and open PR before each session. Read this document, then the roadmap and linked specs. Resume the earliest unresolved dependency in section 6. Review existing code/tests before changes. Use small coherent commits on the development branch. Update the progress ledger and PR description after each increment.

## 3. Source inventory and status

All items below are **committed source, not runtime-qualified implementations**.

| Component | Location | Current state |
|---|---|---|
| Architecture and threat model | PRODUCTION-ARCHITECTURE-ROADMAP.md | Committed first; production gates binding |
| Hybrid cryptography | rust/src/crypto.rs; Cargo.toml | Ed25519 + pinned pqcrypto-mldsa ML-DSA-65; builds; NIST ACVP ML-DSA-65 sigVer (15/15), RFC 8032, XChaCha draft and RFC 7636 vectors pass (2026-12-14, tests/conformance_vectors.rs). FIPS 204 keyGen/sigGen vectors not applicable to this provider (no seeded API) |
| Canonical v3 specification | spec/QAUTH-V3.md | Single normative wire/transcript/bounds/error document derived from the code; historical v1 specs bannered as superseded |
| Token envelope | rust/src/token.rs | Experimental v3; authenticated header/length/binding, encrypted claims, dual signatures, purpose checks |
| Legacy request proof | rust/src/proof.rs | Local nonce hardening; not v3 authorization |
| Unified hybrid resource gate | rust/src/request.rs | Token + dual client proof + tenant/grant/client binding + policy + authoritative state |
| Policy | rust/src/policy.rs | Source-level deny precedence, strict fields, CIDR/MFA/time/owner constraints; full semantic audit pending |
| Durable state | rust/src/postgres_state.rs; migration 0001 | PostgreSQL allowlist, atomic nonce reservation and revocation |
| Code issuance/exchange | rust/src/authorization.rs; migration 0002 | Registered app/redirect/key, S256, proof, atomic code/grant/token creation |
| Refresh/logout | rust/src/authorization/sessions.rs; migration 0003 | Opaque rotating refresh secrets, reuse detection, grant logout and registration withdrawal |
| Identity handoff | rust/src/authorization/identity.rs; migration 0004 | Pinned signed adapter assertion; no real human-authentication provider implementation |
| DB role boundary | migration 0005; deploy/roles.sql | Restricted issuer/resource/retention roles, row-lock marker and irreversible revocation flags |
| OIDC identity adapter | migration 0008; src/oidc.rs; src/bin/qauth-oidc-adapter.rs; src/bin/dev_tools/mock_oidc.rs (test-only); tests/postgres_adapter.rs; deploy/oidc_smoke.py; deploy/keycloak/; spec/EXPERIMENTAL-OIDC-ADAPTER.md | Provider-independent BFF (openidconnect 4.1), durable one-time browser transactions, HMAC-derived state/nonce/PKCE/CSRF, consent, self-service device enrollment tickets, JIT or preregistered subjects; mock-provider flow dev-run passing (2026-12-14); Keycloak stage written, not executed |
| Verification infrastructure | tests/property_v3.rs; tests/postgres_concurrency.rs; fuzz/ (v3 targets); benches/v3_benchmarks.rs; spec/BENCHMARKS.md | Property/negative tests (tamper, truncation, arbitrary input), 8-way races (code, assertion, refresh: exactly one winner, reuse revokes), cargo-fuzz targets for v3 decoders (compile-checked on stable), criterion v3 benchmark with recorded dev numbers |
| Audit chain, monitoring, DR, deployment | migration 0011; admin audit_verify/audit_export/restore_fence; http_support Observer (metrics, x-request-id, JSON access log); deploy/production/*; deploy/RUNBOOK.md | Hash-chained audit with auditor role, restore fence, Prometheus metrics on loopback listener, alert rules, nginx/systemd/env templates, ops+DR runbook; dev-run passing (2026-12-14); templates not validated (no nginx/systemd/promtool locally) |
| Client identity + SDK contract + packaging | src/client_identity.rs; qauth-client-v3 (QAUTH_CLIENT_KEY_FILE); sdks/*/v3 wrappers + tests; scripts/package-native.sh | Sealed persistent client keys (KEK file or OS keychain feature), deadlines/digest pinning/process-group kill in all three wrappers, packaging with checksums and dependency manifest; dev-run passing (2026-12-14) |
| Issuer key lifecycle | src/keystore.rs; src/bin/qauth-keys.rs; migration 0010; qauth-http keystore mode; tests/postgres_keys.rs; spec/EXPERIMENTAL-KEY-LIFECYCLE.md | Sealed software keystore (KEK envelope, AAD-bound windows), rotation with bounded overlap, compromise retirement, audited registry, published key status; dev-run rotation/compromise over HTTP passing (2026-12-14) |
| Versioned policies | migration 0009; src/policy.rs (Policy::parse_validated); src/policy_store.rs; qauth-admin publish/activate/list/get-policy; qauth-http QAUTH_POLICY_SOURCE=database; tests/postgres_policy.rs | Immutable versions, digest-checked activation and rollback, fail-closed refreshing store; dev-run passing incl. live 403/200 over HTTP (2026-12-14) |
| Shared hardening helpers | src/http_support.rs; src/keyfile.rs | Rate limiter, bounded settings, security headers, fallbacks, shutdown; strict key/secret file loading (moved out of qauth-http, reused by adapter/admin) |
| Operator control plane + audit | migration 0007; src/admin.rs; src/authorization/enrollment.rs; src/bin/qauth-admin.rs; tests/postgres_admin.rs; spec/EXPERIMENTAL-CONTROL-PLANE.md | Audited EXECUTE-only admin functions, append-only audit (actor = session_user), hybrid key-enrollment proof of possession, one-way withdrawal; HTTP fixture now registers/enrolls/withdraws through it; dev-run passing (2026-12-14) |
| Bounded retention | migration 0006; postgres_state::purge_expired_state; src/bin/qauth-retention.rs; tests/postgres_retention.rs | Watermark-guarded purge of expired nonces/assertions/codes/tokens/expired grants; dev-run passing (2026-12-14) |
| HTTP reference server | rust/src/bin/qauth-http.rs | Loopback, fixed resource route; per-role DB pools, /readyz, global rate limit, deadlines, JSON 404/405, security headers, graceful shutdown (2026-12-14, dev-run checked) |
| Shared native client | rust/src/bin/qauth-client-v3.rs | Local framed IPC, independent ephemeral keypair, proof generation |
| Fixture tooling | rust/src/bin/qauth-dev-tools.rs | Test-only key generation and synthetic assertion signing; never deploy |
| Python bridge | sdks/python/qauth/v3.py | Native process wrapper |
| Go bridge | sdks/go/qauth/v3/native.go | Native process wrapper |
| TypeScript bridge | sdks/typescript/src/v3.ts | Native process wrapper |
| Integration fixtures | rust/tests/postgres_state.rs; deploy/mac_smoke.py; SDK fixture drivers | Written, not executed |
| Mac harness | deploy/mac-validation.sh; MAC-DEVELOPMENT-HANDOVER.md | Written one-command disposable build/database/HTTP fixture, all three wrappers |
| CI | ../../.github/workflows/qauth-state-verification.yml; qauth-ci.yml | Jobs never start: GitHub account billing lock (see section 5). Workflows corrected 2026-12-14; no CI run has executed code yet |

### Required reading

- [Canonical v3 specification](spec/QAUTH-V3.md) (start here)
- [Production architecture and implementation roadmap](PRODUCTION-ARCHITECTURE-ROADMAP.md)
- [Envelope migration and v3 superseding note](spec/EXPERIMENTAL-V2-MIGRATION.md)
- [Hybrid request gate](spec/EXPERIMENTAL-HYBRID-REQUEST-GATE.md)
- [PostgreSQL state](spec/POSTGRES-SECURITY-STATE.md)
- [Authorization service and sessions](spec/EXPERIMENTAL-AUTHORIZATION-SERVICE.md)
- [Identity handoff](spec/EXPERIMENTAL-IDENTITY-HANDOFF.md)
- [HTTP reference service](spec/EXPERIMENTAL-HTTP-SERVICE.md)
- [V3 native client SDK](spec/EXPERIMENTAL-V3-CLIENT-SDK.md)
- [Policy hardening](spec/EXPERIMENTAL-POLICY-HARDENING.md)
- [Operator control plane](spec/EXPERIMENTAL-CONTROL-PLANE.md)
- [Issuer key lifecycle](spec/EXPERIMENTAL-KEY-LIFECYCLE.md)
- [Versioned policies](spec/EXPERIMENTAL-POLICY-HARDENING.md)
- [OIDC identity adapter](spec/EXPERIMENTAL-OIDC-ADAPTER.md)
- [Mac development handover](MAC-DEVELOPMENT-HANDOVER.md)
- [Operations and DR runbook](deploy/RUNBOOK.md)

Historical QAUTH-CORE.md, QTOKEN-FORMAT.md, QAUTH-POLICY.md, SDK examples and website copy may still describe v1. The explicit v3 implementation/migration notes govern this experimental branch until a reviewed canonical v3 specification replaces historical material. Do not present legacy Go, Python, TypeScript or WASM APIs as conformant v3.

## 4. Protocol overview and security invariants

Trusted external identity adapter authenticates human, verifies consent and transaction state, maps subject and approved application/policy, then signs a one-time identity assertion using its own pinned hybrid keys. Issuer validates assertion and enrollment, atomically consumes assertion ID and issues short-lived code. Client exchanges code with exact redirect/application, PKCE S256 and purpose-separated hybrid proof. One database transaction consumes code, creates grant/session, registers issued access token and stores a digest-only refresh secret. Resource API accepts only after authenticated envelope/claims, token purpose, tenant/grant/client binding, both proof signatures, exact request binding, policy and authoritative durable state checks. Refresh rotates secret and creates new token; freshly authenticated reuse revokes entire grant. Logout revokes the grant. The state adapter must deny missing or unavailable state.

Current defaults: code 60 seconds; signed handoff maximum 120 seconds; proof freshness +/-60 seconds; access token 600 seconds; session idle 7 days, absolute 30 days. Version 0x03 is incompatible with v1/v2; reissue instead of fallback.

HTTP reference routes:
- GET /healthz (liveness only)
- GET /.well-known/qauth-configuration (public verification keys only)
- POST /v3/authorization-code (signed handoff, never raw browser credentials)
- POST /v3/token (authorization_code, refresh_token, logout; separate signed purposes)
- GET /v3/resource (fixed demo operation, server-owned policy context)

See HTTP spec for exact payloads and environment. The server is a single configured tenant/issuer using software key files and bounded blocking workers; loopback behind trusted TLS proxy. Synthetic fixture has a logical HTTPS target but sends only loopback HTTP test traffic. No actual public TLS proxy/IdP integration is established. Never expose test tools or internal trusted issue_code method as a public login endpoint.

## 5. Verified evidence and blockers

GitHub source/commit/branch existence and PR state were confirmed. Master remains unchanged from the stated baseline. No deployment or package publication was performed.

Latest implementation snapshot b87acf7d039d:
- [QAuth CI/CD run 49136803305](https://github.com/Tushar010402/Tushar-Agrawal-Website/actions/runs/49136803305): completed, failure.
- [Isolated state verification run 49136803294](https://github.com/Tushar010402/Tushar-Agrawal-Website/actions/runs/49136803294): completed, failure.
- Prior implementation head d9445b9e008e also failed runs 49136469905 and 49136469943. Earlier runs 49108777518, 49109273097, 49109863001 and 49109863088 failed. Earlier job-log retrieval returned HTTP 404 / BlobNotFound; actual cause remains unestablished.
- No successful Rust compilation, executable run, SQL migration, regression test, SDK fixture, benchmark, FIPS 204 known-answer verification or independent security audit was recorded in the development conversation. The authoring environment was not a validated Mac/Rust/PostgreSQL test environment.
- Formal Mac qualification deferred by owner. Existing harness is written but not proven to pass.

### 2026-12-14 update — CI root cause and first local development runs

**CI root cause established.** Every job in runs 49137123397 and 49137123394 (and the earlier runs) has an empty step list and no runner. The check-run annotation reads: "The job was not started because your account is locked due to a billing issue." No workflow has ever compiled or tested this branch. The fix is an owner action on the GitHub account (billing/spending limit); it is not a code defect. The workflow files were still corrected (see ledger) so they are meaningful once Actions can run.

**First compile and development-time runs** on the owner's development Mac (x86_64, macOS, rustc 1.93.0, Go 1.25.1, Node 24.3.0, Python 3.14.6, local PostgreSQL 14.18, no Docker). These are development feedback runs, **not** formal qualification: Postgres 14 instead of the harness's 16, and a socket/loopback throwaway cluster instead of the Docker container. The formal `deploy/mac-validation.sh` run remains owner-initiated.

| Check (from quantum-shield/qauth) | Result at 09f9baf (stage 1 additions noted in ledger) |
|---|---|
| `cargo check --all-targets --features http-service` | Failed once (E0277, adapter_id `[u8;32]` not ToSql); fixed in f16d214; now passes |
| `cargo check --lib --no-default-features`, `--bins --features postgres-state` | Pass |
| `cargo fmt -p quantum-qauth -- --check` | Pass |
| `cargo clippy --all-targets --all-features -- -D warnings` | Pass for quantum-qauth (path dependency quantum-shield still warns; out of scope) |
| `cargo test --all-features` (53 lib unit tests) + `cargo test --doc` | Pass |
| `cargo test --features postgres-state --test postgres_state -- --ignored` against a fresh `qauth_test` | Pass (1 integration test: concurrency, nonce replay, revocation) |
| Migrations 0001–0005 + `deploy/roles.sql` on a fresh database | Apply cleanly with ON_ERROR_STOP |
| `deploy/mac_smoke.py` against a local `qauth-http` (restricted issuer/resource login roles, random passwords, loopback TCP) | Pass via Python, Go and TypeScript wrappers (TypeScript run includes application withdrawal) |
| Python SDK: black, ruff, mypy, pytest | Pass (25 tests) |
| Go SDK: gofmt -s, go vet, go test | Pass |
| TypeScript SDK: eslint, tsc --noEmit, vitest, tsup build | Pass (22 tests) |

The local smoke run used an uncommitted scratch wrapper that replicates the HTTP half of `mac-validation.sh`, with a `docker` shim that redirects `docker exec … psql` to the local cluster. The committed harness was not modified. Not yet run anywhere: Postgres 16, the Docker harness end to end, `cargo build --release`, cargo-audit, fuzzing, benchmarks, FIPS 204 known-answer vectors, Windows/Linux, and Node 18/20 or Python 3.9–3.12 matrices.

Never claim "all development done" merely from the source inventory. Never suppress errors, disable required checks, use "|| true" to hide test failures, drop negative tests or weaken cryptographic checks to get green CI. Investigate real diagnostics in the Mac phase. A provider/API mismatch or compile error is a development defect to fix.

## 6. Remaining development queue (before declaring a qualification candidate)

Mark only with evidence. Distinguish a source-complete candidate from a qualified release. The current reference implementation covers the basic flow but these are outstanding engineering tasks. Choose safe independent work if a dependency is blocked.

### P0 — cryptographic correctness and reference profile

- [ ] Reconcile v3 token/proof/identity/session/policy specs and README/demo/CLI documentation into one canonical reviewed contract.
  - [x] 2026-12-14 spec/QAUTH-V3.md: profile, versions/no fallback, primitives, exact envelope/proof/transcript layouts, purposes, bounds, lifetimes, error mapping, known gaps; QAUTH-CORE/QTOKEN-FORMAT bannered superseded, QAUTH-POLICY bannered with the v3 restriction. Every layout/constant checked against the code at this commit.
  - [ ] Open: independent review of the document; README/demo/CLI/website copy still describe v1 (not changed on this branch); strict canonical CBOR claims decoding; header timestamp check; first line of this item remains open until reviewed. Define exact profile IDs, transcript domains, claim and key sizes, version/type restrictions, canonical serialization, request target semantics, parser bounds and error semantics. Explicitly reject unsupported versions and duplicate/ambiguous encodings; prevent legacy fallback.
- [ ] Review provider crate/API/feature compatibility, actual MSRV/platform support, entropy sources, dependency pinning/lockfile, unnecessary dependencies, key import and zeroization. Adopt published FIPS 204 known-answer vectors and independent interoperability fixtures with synthetic keys; execute at qualification stage. No bespoke cryptographic primitive or FIPS certification claims.
  - [x] 2026-12-14 Cargo.lock tracked. Published vectors adopted and passing in development: NIST ACVP ML-DSA-65 sigVer external/pure (15/15, upstream commit pinned in tests/vectors), RFC 8032 Ed25519 TEST 1, draft-irtf-cfrg-xchacha-03 A.3.1 (+ tamper/AAD rejection), RFC 7636 PKCE, key-ID derivation.
  - [ ] Open, owner decision: pqcrypto-mldsa 0.1.2 has no seeded keygen or deterministic signing, so ACVP ML-DSA keyGen/sigGen cannot run. Options: keep provider and accept sigVer-only evidence, or evaluate a provider with those APIs (e.g. RustCrypto ml-dsa) after review. MSRV, platform matrix, zeroization review open.
- [ ] Audit unified gate, mandatory issuance binding, policy evidence (including missing deny-condition evidence), token lifetime and key/version separation. Review all low-level/legacy APIs, WASM and examples; fence unsupported authorization paths. Add negative tests and deterministic conformance vectors.
  - [x] 2026-12-14 Legacy v1 request proof, in-memory revocation, WASM bindings, demo CLI, example and legacy benchmark gated behind the default-off `legacy-v1` feature (default builds cannot reach a non-v3 authorization path; CI --all-features still builds/tests them); legacy Go package marked Deprecated; SDK READMEs already warn. Negative tests: property tests (stage 10), published vectors (stage 4). Key/version separation: key sets per header key ID (stage 7); token lifetime 600 s with verification overlap (stage 7).
  - [ ] Open: independent review of the unified gate and policy evidence semantics (reviewer, not code).

### P0 — real identity and trust boundaries

- [ ] Implement concrete standards-based trusted identity adapter (configurable OIDC provider recommended; owner must choose real provider before production).
  - [x] 2026-12-14 Owner decision: provider-independent OIDC, self-hosted Keycloak as reference. Implemented qauth-oidc-adapter (maintained openidconnect library for discovery/JWKS/ID-token verification with asymmetric allow-list, nonce, at_hash, max_age/acr), durable one-time browser transactions (digest-only, row-locked stages), HMAC-derived state/nonce/PKCE/CSRF, __Host- SameSite=Lax cookie, origin/fetch-site checks, consent with remembered approvals (always re-prompts when enrolling a device), self-service enrollment tickets bound to proof of possession, preregistered or audited JIT subjects, RFC 9207 iss on redirects, retention of adapter state. Development-run evidence with the test-only mock provider.
  - [ ] Open: execute the Keycloak stage (QAUTH_RUN_KEYCLOAK_FIXTURE=1; needs Docker and ~1 GB disk), OIDC back-channel logout, multiple providers per instance, carrying acr/amr into tokens (format change), passkeys. Use maintained library for actual IdP verification, issuer/audience/key trust, nonce/state, PKCE, redirect binding, auth freshness/assurance, subject mapping and consent. Implement durable, one-time browser transaction state, CSRF and secure BFF cookies; use only local synthetic test provider during development. Never sign arbitrary untrusted user-supplied claims or repurpose fixture signer for real auth.
- [ ] Build approved application/client registration and key enrollment proof ceremony, rotation and withdrawal control plane. Registration database tables exist, but admin APIs and secure enrollment/consent lifecycle are not complete. Ensure tenant and application scope, least-privilege administrative operations and audit. No unauthenticated admin endpoints.
  - [x] 2026-12-14 Migration 0007 audited admin functions (EXECUTE-only `qauth_admin_runtime`), append-only audit log, `qauth-admin` CLI (no network admin surface), hybrid enrollment proof of possession (single use, no re-enrollment of withdrawn keys), one-way withdrawals with grant revocation. Development-run evidence only.
  - [ ] Open: consent lifecycle, operator approval/separation-of-duties workflow, key rotation ceremony beyond enroll-new/withdraw-old, audit read/export and retention, tenant self-service.
- [ ] Complete HTTP integration with authenticated adapter trust boundary, exact authority/routing/canonicalization, TLS edge, headers/body limits, rate limiting, safe error mapping, cache-control, dependency readiness, bounded worker/pool lifecycle, connection timeouts and cancellation. The current fixed demo resource is not general-purpose production middleware.
  - [x] 2026-12-14 Per-role connection pools (reuse except after DB-layer failure, idle probe and retirement), /readyz (roles + schema), global token-bucket rate limit (429 + Retry-After), configurable worker bound and request deadline, JSON 404/405, security headers, graceful SIGTERM shutdown. Development-run evidence only.
  - [ ] Open: TLS edge/proxy configuration and per-client limits, authenticated identity-adapter channel, general resource middleware (beyond the fixed demo route), load/soak benchmarks.

### P0/P1 — durable state, sessions and policy

- [ ] Review existing SQL 0001–0005 and roles.sql; add stronger tests for owner/issuer/resource privilege isolation, row locks, transactional application/client/key revoke and no-reactivation constraints. Verify concurrent refresh, revoke versus resource, duplicate code/assertion/proof, timeout, rollback, lost response and uncertain commit behavior. Test logout behavior, absolute/idle expiry, expired/consumed refresh, wrong client and restart. No stale-state failover or silent acceptance.
- [ ] Design and implement bounded proof nonce, identity assertion, code and refresh retention with conservative clock-rollback and restore safeguards. Never remove records still required for replay or reuse detection. Add durable audit/outbox, recovery/runbooks and safe database writer/readiness rules. Add secure connection pooling and worker supervision.
  - [x] 2026-12-14 Bounded retention with deletion watermark, clock step-back refusal, EXECUTE-only retention role, `qauth-retention` operator binary, retention/restore runbook (spec/POSTGRES-SECURITY-STATE.md). Development-run evidence only.
  - [ ] Durable audit/outbox, automated restore fencing, readiness rules, connection pooling and worker supervision remain open.
- [ ] Complete versioned tenant policy lifecycle/admin and trusted attribute/relationship sources.
  - [x] 2026-12-14 Versioned lifecycle: static publication validator (no ignored security conditions), immutable versions, digest-checked activation, rollback, audited; resource services evaluate the active version with bounded refresh and fail-closed staleness; live-grant semantics documented and tested (spec/EXPERIMENTAL-POLICY-HARDENING.md). Development-run evidence only.
  - [ ] Open: trusted attribute/relationship providers, multi-person activation approval, staged rollout. Strictly reject unsupported rule semantics; no ignored security conditions. Ensure policy changes and revocation semantics apply to live grants according to documented policy. Define and test safe rollback.

### P1 — SDK and operational development

- [ ] Extend existing native bridge and HTTP fixture into validated wrapper contracts; add direct SDK tests for malformed IPC, deadlines and lifecycle.
  - [x] 2026-12-14 Same wrapper contract in Python/Go/TypeScript (deadline, digest pin, from_env, process-group kill, strict framing) with fake-engine tests; persistent sealed client identity in the engine (KEK file; OS keychain on macOS/Windows behind a feature); native packaging script with checksums and Cargo.lock manifest; persistent identity proven across engine restarts in mac_smoke. Development-run evidence only.
  - [ ] Open: os-keychain backend not exercised (interactive OS prompts), hardware-backed keys, wheels/FFI/N-API packaging, signed provenance/SPDX SBOM, reproducible-build verification, browser profile (BFF is the supported path). Ephemeral process keys are not persistent identity. Implement secure platform key storage, packaging/native ABI/BFF strategy, and browser/WASM support or explicitly scope unsupported targets out with owner approval. All conformant SDKs must share the same cryptographic protocol and never downgrade.
- [ ] Verification infrastructure (fuzz, property, concurrency, benchmarks).
  - [x] 2026-12-14 Property tests on stable for every v3 decoder (arbitrary input never accepted, any single-byte tamper of token/proof rejected, PKCE exactness); concurrency races from independent connections (10/10 repeated runs); v3 cargo-fuzz targets replacing two broken legacy targets; v3 criterion benchmark with recorded development numbers (spec/BENCHMARKS.md).
  - [ ] Open: actually run cargo-fuzz (needs nightly), HTTP load test with p95/p99 and comparison with OAuth/OIDC+DPoP/mTLS, chaos/failover tests, cross-platform runs.
- [ ] Review and extend existing deploy/mac-validation.sh and deploy/mac_smoke.py; don't rewrite them unnecessarily. Add missing negative/race/role tests, fixture assertions for all five migrations, independent conformance vectors and cross-platform SDK tests. Ensure isolated fixture credentials and keys are never logged or committed. Add native format/clippy/audit/fuzz/benchmark tasks, record failure accurately. Real TLS/proxy and real IdP qualification are distinct from the loopback synthetic smoke fixture.
- [ ] Durable audit integrity, monitoring and recovery (cross-cutting).
  - [x] 2026-12-14 Audit hash chain (0011) with gapless head, auditor-only verify/export, tamper and truncation detection; restore fence (watermark + optional revoke-all, audited); Prometheus metrics on a separate loopback listener, request IDs, secret-free JSON access logs; nginx TLS edge, hardened systemd units with credentials, retention and audit-verify timers, env examples, alert rules, RUNBOOK.md (bring-up, rotation, policy change, backup/restore, incidents). Harness ends with an audit-chain verification of the whole run.
  - [ ] Open: restore drill, transactional outbox to an external event bus, templates validation (nginx -t, systemd-analyze, promtool), automated backups.
- [ ] Add secure issuer key management lifecycle, controlled rotation/retirement, audience/tenant encryption-key scope and KMS/HSM/keystore integration as applicable.
  - [x] 2026-12-14 Key sets (signing + claims key, keyed by header key ID), sealed software keystore with KEK envelope and AAD-bound windows, rotation overlap bounded by token lifetime, compromise retirement, qauth-keys tool, audited shrink-only registry (0010), periodic reload with readiness, published key status. Development-run evidence only.
  - [ ] Blocked (owner decision): KMS/HSM KeyWrapper provider. Open: per-audience encryption keys, adapter-key rotation without restart, backup/recovery drills. Complete deployment/config templates and TLS reverse proxy, safe monitoring, redacted structured audit, dependency/security review, reproducible build and release provenance. Production deployment and package publishing remain unauthorized.
- [ ] Finish release/migration plan, security response docs and qualification evidence template. Benchmark against modern OAuth/OIDC+DPoP/mTLS; don't assert QAuth superiority before measured comparison. Review legacy website docs/claims for migration needs, but do not modify live site in this branch.

## 7. Mac qualification runbook — when owner starts testing

The committed harness is the primary entry point, not an instruction to create another harness. Prerequisites: Intel or Apple Silicon Mac, current stable Rust (declared 1.85 floor not verified), Xcode CLT, Git, Docker Desktop running, Python 3.9+, Go 1.21+, Node 20+ and npm. Check disk/RAM and toolchain first. Do not install packages on the owner's machine without authorization. Use a separate checkout and no real credentials. From QAuth directory:

```bash
uname -m
sw_vers
git status --short --branch
git rev-parse HEAD
rustc -Vv
cargo -V
clang --version
python3 --version
go version
node --version
docker version
df -h .
QAUTH_RUN_DISPOSABLE_FIXTURE=1 bash deploy/mac-validation.sh
```

Read [MAC-DEVELOPMENT-HANDOVER.md](MAC-DEVELOPMENT-HANDOVER.md) and script source first. Script runs Rust library tests with http-service, builds debug qauth-http/qauth-client-v3/qauth-dev-tools, creates fresh private-loopback PostgreSQL 16 container and runs ignored DB integration test against qauth_test. It then creates separate qauth_http_test, applies 0001–0005, sets restricted roles, generates independent temporary issuer/adapter keys, starts a loopback service, runs synthetic HTTP fixture through Python, Go and TypeScript drivers, and exercises assertion replay, code reuse, resource proof replay, refresh rotation, reuse revocation, logout and application withdrawal. Logs are stored in a private temporary report directory. Cleanup should affect only script-created resources. No real human login or public HTTPS/IdP integration is tested. Inspect scripts before execution. No production DB or server credentials are needed.

A nonzero exit is a real failure. Capture exact diagnostics and fix on this branch. Repeat with a fresh fixture. Do not apply migrations to the live database. Do not run cargo publish or release scripts. Do not use shell tracing or upload unredacted report logs.

Additional native qualification commands from qauth/rust/ (run and record each result separately):

```bash
cargo metadata --no-deps --format-version 1
cargo fmt --all -- --check
cargo check --lib --features postgres-state
cargo check --bins --features http-service
cargo test --doc
cargo test --all-targets --features http-service
cargo clippy --all-targets --features http-service -- -D warnings
cargo build --release --features http-service --bin qauth-http \
  --bin qauth-client-v3 --bin qauth-dev-tools
```

Review actual dependency lockfile and run dependency audit (cargo-audit installed with owner approval). Review WASM/legacy/all-features separately; the native fixture does not qualify legacy APIs or unsupported targets. Add conformance, fuzz, performance, concurrency, failure-injection and recovery tests as defined in roadmap. Use published vectors, not self-generated round trips alone. Benchmark on documented hardware: p50/p95/p99 latency, CPU, memory, throughput, header/wire size and DB lock latency. Compare against modern OAuth/OIDC+DPoP/mTLS. Performance values in roadmap are proposed targets, not achieved results.

## 8. Definition of done and session contract

Development candidate: planned source features and integration wiring completed or explicitly scoped out with owner approval, authored tests and disposable harness, reviewed migration/operating docs, known critical source issues addressed, exact candidate commit identified. This is NOT a qualified release.

Qualified candidate: actual passing builds and required tests, standard vectors and interoperability, audited role isolation, negative cases, concurrent replay/revocation and refresh, recovery/restore and performance evidence, security review and resolved/accepted risks. Independent cryptographic review and separate owner approval are required before merge/deployment/publication. Do not mark production ready based on a smoke test.

Every Claude Code session must:
1. Read this handoff and roadmap, verify HEAD, inspect local work and latest CI/PR.
2. Work from the earliest incomplete dependency. Preserve prior work and respect the owner's development-first/testing-later instruction.
3. Commit focused changes to the same development branch, never master. Do not force push. If blocked, record actual blocker and continue independent authorized work.
4. Update this ledger with date, commit, source files, completed items, remaining tasks, command/exit codes if run, known limitations and next action. Store redacted evidence in the repository only when appropriate; no secrets. Update draft PR summary so it matches actual state.
5. Report separate statuses: committed/source-complete, compiled, tests passed, conformance-qualified, externally audited, deployed. Never fabricate evidence.

## 9. Progress ledger (append future entries)

| Date | Commit/evidence | Result |
|---|---|---|
| 2026-12-13 | 9fda973ab438 | Architecture roadmap before code |
| 2026-12-13 | 97f16fa5eace, 01c890604354 | Envelope/binding and nonce source hardening |
| 2026-12-13 | 72a87e81507b, 67ee5c7d5178 | Candidate ML-DSA-65 migration and hybrid gate |
| 2026-12-13 | 60828e6ca75b, 03fa4c6f8bfa | Durable PostgreSQL state and authored integration tests |
| 2026-12-13 | d9656dd75874, dc58c79e1294 | Code issuance/PKCE and integration test source |
| 2026-12-13 | 247d362cdb8b | Refresh rotation, grant logout, withdrawal triggers |
| 2026-12-13 | 7f1f0e24d576 | Signed identity handoff |
| 2026-12-13 | 32302e6c8245 | Native HTTP reference service |
| 2026-12-13 | 1d1c0e2c872d | Shared native client and three SDK wrappers, fixture tools |
| 2026-12-13 | d9445b9e008e | Policy and exact HTTP routing hardening |
| 2026-12-13 | abf02ff1d9e3 | Mac harness, role boundaries and initial HTTP smoke |
| 2026-12-13 | b87acf7d039d | Python/Go/TypeScript HTTP fixture coverage authored |
| 2026-12-13 | CI 49136803305, 49136803294 | Both failed. No passing runtime evidence. Formal Mac validation deferred. |
| 2026-12-13 | HANDOFF.md + CLAUDE.md | Continuation ledger and runbook; documentation only |
| 2026-12-14 | CI annotations | Root cause of every CI failure: jobs never started (GitHub account billing lock). Owner action required |
| 2026-12-14 | f16d214 | First compile: fixed E0277 (identity adapter id bound as bytea slice) |
| 2026-12-14 | d958932 | vitest no longer loads the website's root PostCSS/Tailwind config |
| 2026-12-14 | 9534712, 21d2961 | rustfmt; clippy -D warnings clean; completed an assertion-less subject-revocation test |
| 2026-12-14 | ec3073c | Cargo.lock tracked; stable-only rustfmt.toml; wasm-feature lints fixed |
| 2026-12-14 | 09f9baf | Python/Go/TS SDKs pass their CI lint/type/test gates; CI fmt scoped to crate; CI TS job no longer masks failures with `\|\| true` |
| 2026-12-14 | local dev runs at 09f9baf | Unit, Postgres integration and the HTTP smoke fixture (Python/Go/TS) pass. Development evidence only (PG14, no Docker); formal qualification still pending |
| 2026-12-14 | research sprint R2: a75c340, 4966be4, 1c43be2 | Formal model executed (TLC: safe passes 144,896 states, 3 controls fail as designed); ML-DSA-65 ACVP conformance closed (RustCrypto/libcrux full battery, PQClean interop 9/9); RFC 10073 composite validated byte-exact vs official LAMPS vector, ML-DSA half non-separable at zero size cost; compromise matrix. Tracks C/D (session auth, transaction engine) are local-only (public repo). research/security-innovation/ |
| 2026-12-14 | R2-GPU: branch qauth/r2-key-compromise-gate (see git log) | Key-compromise propagation: migration 0012 `authorize_request_keyed` (registry read inside the atomic gate, FOR SHARE vs the compromise's FOR UPDATE), resource role granted only the keyed function, SecurityCheck.issuer_key_id from the verified header. Formal: QAuthKeyProp.tla, TLC: pre-0012 violates S3, satisfies only S3w (6,699,776 states); with 0012 S3 + NoForgedAcceptance hold (1,231,616 states); non-atomic control fails. Independent checker research/formal/independent-checker/qmc.py reproduces TLC's original run exactly (144,896/795,649/13) and every new verdict. Dev runs (Mac, PG14): postgres_state (new compromise race, lock wait observed), retention, keys, 54 lib tests, clippy -D warnings (http-service, oidc-adapter), e2e at reload 3600 s: refused in 0.2 s; pre-0012 control still accepted. Fixed SIGTERM abort (exit 134) in qauth-http/qauth-oidc-adapter: e2e now exits 0 |
| 2026-12-14 | research sprint R1: 96903f1 + docs commit (see git log) | Compact presentation (library, qauth-http, client engine), payments demo route, 14-profile comparison harness, interleaved CPU method, two-instance e2e harness, TLA+ model (not run), research/ documents. Dev runs: 8 DB + 79 lib + bin + 5 vector + 11 property tests pass; clippy clean (default, oidc-adapter, all features); e2e: demo 21/21, replay races 50/50 with one winner, revocation 0 late acceptances, outage 40/40 got 503, key compromise refused in 1.01 s, k6 12,000/12,000 authorized. Fixed: key ID derived 3-4× per request; harness generated keys before the scope existed |
| 2026-12-14 | stage 11: legacy fencing + release documents (see git log) | legacy-v1 feature gate (proof, revocation, WASM, CLI, example, legacy bench), Go legacy package Deprecated, release.sh guard, SECURITY.md, spec/RELEASE-AND-MIGRATION.md (gates G1–G10), QUALIFICATION-EVIDENCE-TEMPLATE.md, MAC-DEVELOPMENT-HANDOVER.md rewritten for the current harness. Dev runs: clippy clean for default, oidc-adapter and all features; full regression and flows pass |
| 2026-12-14 | stage 10: verification infrastructure (see git log) | property_v3 (11 tests), postgres_concurrency (passes 10/10), v3 fuzz targets (cargo check on stable), v3 bench run in release profile (numbers in spec/BENCHMARKS.md); harness + CI run the race test |
| 2026-12-14 | stage 9: audit chain, monitoring, DR, deployment templates (see git log) | Migration 0011, auditor role, restore fence, observer + metrics listener in both services, production templates, RUNBOOK. Dev runs: 7 DB tests (incl. audit/fence with tamper and truncation detection), 76 lib + 4 bin + 5 vector tests, HTTP smoke (Python with metrics scrape: no secrets in logs/metrics, /metrics 404 on public listener), Go, OIDC, end-of-run audit chain intact. Fixed: qauth-admin audit commands rejected empty input |
| 2026-12-14 | stage 8: SDK contract, persistent client identity, packaging (see git log) | client_identity module + engine wiring, wrapper hardening and tests in 3 SDKs, package-native.sh run and verified, mac_smoke persistent identity. Dev runs: Python 38 / Go (race) / TS 32 SDK tests, HTTP smoke via Python (rotation, persistent identity, policy), Go, TS, OIDC flow pass |
| 2026-12-14 | stage 7: issuer key lifecycle (see git log) | Keystore + qauth-keys + migration 0010 + qauth-http keyring with reload; harness runs keystore mode, rotation/compromise in Python pass; CI keys test. Dev runs: keys DB test, keystore unit tests, HTTP smoke (Python with rotation/compromise + policy toggle, Go), OIDC flow pass |
| 2026-12-14 | stage 6: versioned policy lifecycle (see git log) | Migration 0009, Policy::parse_validated, PolicyStore, admin commands, qauth-http database policy source, harness/CI policy test, live tighten/rollback in mac_smoke. Dev runs: policy DB test, all earlier DB tests, unit tests, HTTP smoke (Python/Go) with live policy toggle, OIDC flow pass |
| 2026-12-14 | stage 5: OIDC identity adapter (see git log) | Migration 0008, oidc module, qauth-oidc-adapter, test-only mock provider in qauth-dev-tools, admin create-oidc-subject/withdraw-consent, http_support/keyfile refactor (no duplicated helpers), harness OIDC stage + optional Keycloak stage, CI adapter test. Dev runs: adapter DB test, OIDC browser flow (incl. 7 provider fault modes, CSRF/origin/state/replay refusals), all earlier DB/unit/vector tests and HTTP smoke pass. Fixed during run: device enrollment silently accepted under remembered consent |
| 2026-12-14 | stage 4: canonical v3 spec + published vectors (see git log) | spec/QAUTH-V3.md; tests/conformance_vectors.rs with NIST ACVP ML-DSA-65 sigVer, RFC 8032, XChaCha A.3.1, RFC 7636 (values copied from the published documents, not memory); historical specs bannered. Dev run: 5/5 vector tests pass (provider agrees with NIST on all 15 sigVer vectors) |
| 2026-12-14 | stage 3: HTTP service hardening (see git log) | Pools, readiness, rate limit, deadlines, fallbacks, headers, graceful shutdown; mac_smoke checks /readyz, 404/405 and headers. Found and fixed during dev run: SIGTERM panic (synchronous clients dropped inside the async runtime) and stale pooled connections after a DB restart (idle probe). Dev runs: HTTP smoke via Python/Go/TS, live checks listed in spec/EXPERIMENTAL-HTTP-SERVICE.md, 3 DB tests, 56 lib + 3 service unit tests pass |
| 2026-12-14 | stage 2: operator control plane (see git log) | Migration 0007, admin module, enrollment proof, qauth-admin, client `enrollment_proof` op, roles.sql/harness/CI wiring; mac_smoke registers/enrolls/withdraws via qauth-admin. Dev runs: admin test, retention test, state test, 56 unit tests pass; HTTP smoke passes via Python, Go and TypeScript; audit trail shows fixture admin login as actor |
| 2026-12-14 | stage 1: bounded retention (see git log) | Migration 0006, purge API, qauth-retention bin, `postgres-tls` feature (shared TLS connect moved out of qauth-http), retention role in roles.sql, harness + CI run the new retention test. Dev runs: retention test pass (mutation of the watermark trigger caught), state test pass, HTTP smoke pass via Python and Go with 0006 applied |

**Owner action needed:** clear the GitHub billing lock so Actions can run; until then CI gives no signal.

**Next action (owner, research):** allow running TLC (`research/formal/README.md`); decide on patent review before publishing the branch or paper; name clearance.

**Next action (owner):** clear the billing lock; free disk and start Docker; run `QAUTH_RUN_DISPOSABLE_FIXTURE=1 [QAUTH_RUN_KEYCLOAK_FIXTURE=1] bash deploy/mac-validation.sh` from a fresh checkout and record results in `QUALIFICATION-EVIDENCE-TEMPLATE.md`; decide KMS/HSM and ML-DSA provider questions. **Next action (any agent):** fix whatever the formal run finds, then the open §6 items that need no owner decision (load-test tool, cargo-fuzz on nightly, restore drill in staging), updating this ledger each time.

**2026-12-14 R2-GPU / R3:** key-compromise propagation fixed and verified (R2-F1); Linux PG16 development run and benchmark reproduction complete; mathematical lattice track complete with HA1 and HA2 rejected on evidence (see §0). **Owner decisions needed:** (1) the ML-DSA provider choice, now with a measured cost: full ACVP self-testability costs about 30% of verification throughput; (2) GPU/Qwen sharing policy with LiquorPro, still unanswered — no GPU work has been attempted without it; (3) the private test contract for Session A's transaction-authorization engine, so Session B can run the independent validation it is tasked with. Track ownership is settled: Session B does not build the engine.
