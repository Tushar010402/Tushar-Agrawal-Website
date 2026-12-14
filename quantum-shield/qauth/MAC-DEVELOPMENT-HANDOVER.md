# QAuth experimental v3: Mac qualification handover

Branch: `qauth/security-hardening-20261213`, draft PR #1. All changes are isolated: no merge, release, live credentials or deployment.

This is a **development candidate**, not a qualified authentication platform. `HANDOFF.md` holds the exact commit, the ledger and the open items. `spec/RELEASE-AND-MIGRATION.md` lists the release gates.

## What the candidate contains

- **Protocol (`spec/QAUTH-V3.md`):**
  - hybrid ML-DSA-65 + Ed25519 issuer signatures and client proofs;
  - an authenticated, encrypted token envelope;
  - purpose-separated transcripts;
  - published-vector conformance tests.
- **PostgreSQL state (migrations 0001–0012):**
  - replay and revocation;
  - code, PKCE and session lifecycle;
  - bounded retention with a deletion watermark;
  - audited control plane;
  - OIDC adapter state;
  - versioned policies;
  - issuer key registry;
  - hash-chained audit with restore fencing.
- **Services and tools:**
  - **`qauth-http`:** pools, readiness, rate limit, deadlines, keystore rotation, database policy source, metrics.
  - **`qauth-oidc-adapter`:** provider-independent; Keycloak is the reference.
  - **Operator tools:** `qauth-admin`, `qauth-keys`, `qauth-retention`.
  - **Native engine:** `qauth-client-v3`, with a persistent sealed identity.
- **SDK wrappers (Python, Go, TypeScript):** one hardened contract. Legacy v1 APIs are fenced behind the `legacy-v1` feature or deprecated.
- **Verification:** property, concurrency, conformance and fuzz-target sources, benchmarks.
- **Deployment:** templates and `deploy/RUNBOOK.md`.

## Prerequisites

| Requirement | Detail |
|---|---|
| Machine | Intel or Apple Silicon Mac |
| Rust | Current stable (≥ 1.88 for the `oidc-adapter` feature) |
| Toolchain | Xcode command-line tools, Git |
| Docker | Docker Desktop **running** |
| Languages | Python 3.9+, Go 1.21+, Node 20+ with npm |
| Free disk | At least **8 GB** for the Rust builds, the PostgreSQL image and npm (plus about 1 GB for the optional Keycloak image) |

The development Mac fell below 1 GB of free disk during development; check `df -h .` first. The script installs nothing and uses no real identities or credentials.

## Run

From a fresh worktree or clone of the branch, not the live website checkout:

```bash
cd quantum-shield/qauth
QAUTH_RUN_DISPOSABLE_FIXTURE=1 bash deploy/mac-validation.sh
# Optional: the same browser flow against a disposable Keycloak
QAUTH_RUN_DISPOSABLE_FIXTURE=1 QAUTH_RUN_KEYCLOAK_FIXTURE=1 bash deploy/mac-validation.sh
```

The script runs these stages in order:

1. **Rust:** library tests, then a build of every binary with `oidc-adapter`.
2. **PostgreSQL:** a fresh PostgreSQL 16 container, then one fresh database per integration test: state, retention, admin, adapter, policy, keys, audit and fencing, concurrency.
3. **HTTP fixture database:**
   - migrations 0001–0012, `roles.sql` and one LOGIN per runtime role;
   - the fixture policy is published and activated through `qauth-admin`;
   - issuer keys come from a sealed keystore generated with `qauth-keys`.
4. **HTTP flow, Python:** signed handoff, code, token, resource, replay, refresh rotation and reuse revocation, logout. Also issuer key rotation and compromise, a persistent client identity across engine restarts, and a live policy tighten (403) and rollback (200).
5. **HTTP flow, Go:** the same flow.
6. **OIDC adapter browser flow (test-only mock provider):** enrollment ticket, consent, CSRF/origin/state/replay refusals, remembered consent, seven provider fault modes, denial.
7. **Optional Keycloak stage.**
8. **HTTP flow, TypeScript:** ends with application withdrawal.
9. **Audit chain verification** over everything the run recorded.

Logs go to a private report directory printed at the end. Only resources the script created are cleaned up. **A non-zero exit is a real failure:** capture it in `QUALIFICATION-EVIDENCE-TEMPLATE.md`, fix it on the branch and rerun from a fresh fixture. Never weaken checks to obtain a pass.

## Development-run evidence so far (not qualification)

Everything above except Docker, PostgreSQL 16 and Keycloak has been executed on the development Mac (x86_64, PostgreSQL 14 throwaway cluster, no Docker). See the `HANDOFF.md` ledger for each stage's commit and results. CI has never run: GitHub reports an account billing lock.

## Still required after a passing run

- Release gates G1–G10 in `spec/RELEASE-AND-MIGRATION.md`.
- Independent cryptographic review.
- Cargo-fuzz campaigns.
- Load testing against OAuth/OIDC with DPoP or mTLS.
- A restore drill.
- Choosing a KMS/HSM provider.
- Executing the os-keychain backend interactively.
- Owner approval for any merge, deployment or publication.
