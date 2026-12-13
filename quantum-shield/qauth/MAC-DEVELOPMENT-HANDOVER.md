# QAuth experimental v3 — development handover

Branch: qauth/security-hardening-20261213. Draft PR #1. All changes isolated; no merge, release, live credentials or deployment. This is a candidate reference implementation, NOT a qualified authentication platform.

## Development delivered

- Hybrid ML-DSA-65 + Ed25519 issuer signatures and client proof, authenticated encrypted envelope, explicit version/type checks.
- Unified request authorization, tenant/grant/key binding, policy evaluation, transactional PostgreSQL replay/revocation.
- Application/redirect/key registration state, PKCE S256 single-use code exchange, atomic token registration.
- Opaque rotating refresh secrets, reuse detection, logout, registration withdrawal revocation, trusted signed identity handoff.
- Loopback native HTTP reference service and shared native client bridge for Python/Go/Node. Independent disposable key and synthetic identity fixture.
- Five SQL migrations, runtime database role separation template, source-level regression tests and an integrated local validation script.

## Mac validation — run only when ready

Prerequisites: current stable Rust (declared minimum 1.85, actual MSRV must be tested), Xcode command-line tools, Docker Desktop running, Python 3.9+, Go 1.21+, Node 20+ and npm, and enough free disk for Rust builds and PostgreSQL image. No server credentials needed. Do not run the fixture on a production database. Clone/checkout the draft branch in a fresh worktree, not the live website directory:

```bash
git clone --branch qauth/security-hardening-20261213 \
  https://github.com/Tushar010402/Tushar-Agrawal-Website.git qauth-development
cd qauth-development/quantum-shield/qauth
QAUTH_RUN_DISPOSABLE_FIXTURE=1 bash deploy/mac-validation.sh
```

The script never changes master, publishes packages, or configures a remote server. It builds the native binaries, runs Rust library tests, creates a fresh loopback PostgreSQL container, runs database integration tests, creates a second disposable database with restricted issuer/resource roles, generates temporary fixture keys, starts the local HTTP service, and exercises the signed assertion → code → token → protected resource → refresh → reuse detection → logout flow independently through Python, Go and TypeScript wrappers, then tests application withdrawal with the final client. It prints the private report directory and cleans up its own fixture process, container and key directory. The script does not install dependencies or use real identities. A non-zero exit is a failure; inspect the logs, correct the source, and repeat from a fresh fixture. Never weaken checks to obtain a pass.

Additional checks after the native fixture passes: cargo fmt --all -- --check, cargo clippy --features http-service --lib -- -D warnings, cargo audit after generating/reviewing the lockfile, fuzz targets, published NIST known-answer vectors, additional Go/Python/TypeScript cross-platform interoperability, malformed request and concurrency tests, latency/size measurement, TLS/proxy testing, and independent cryptographic review. The legacy SDK/WASM APIs and historical demos are not qualified by this script.

## Remaining engineering and production gates

The reference service uses a pinned external signed identity adapter, not a complete OIDC provider, passkey ceremony or consent UI. A real adapter must be integrated with the customer's chosen identity provider and correctly bind user authentication, browser transaction state, consent and enrollment. No production password flow is implemented. Persistent hardware-backed client keys, platform-native SDK packaging, browser/WASM parity, versioned tenant policy administration, production KMS/HSM and key rotation, connection pooling, bounded nonce/refresh retention and recovery/replication, TLS edge and operational infrastructure, release process and external review are not delivered as fully verified production components. Do not represent them as complete. Use the roadmap gates to track these tasks; no merge/deploy/publish until explicit approval and successful evidence.

CI previously reported failures without accessible logs; no passing Rust/PostgreSQL execution is recorded. All new tests and scripts are authored for later validation. Record exact commit, platform, toolchain, command, exit code, logs and findings in a validation report.
