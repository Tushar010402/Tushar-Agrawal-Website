# Launch readiness assessment

**Date:** 2026-12-14.

**Verdict: not ready for public launch or commercial use.** The research shows a working, measurable design. Every gate between it and a launch is listed below, with its owner.

> **Superseded in part (2026-12-14).** Several rows below have moved since this was written: TLC has been run, the benchmarks have been reproduced on clean hardware with four corrections, the ML-DSA provider question is decided, and PostgreSQL 16 integration passes. `CONSOLIDATED-SECURITY-REPORT.md` §4 carries the current gate table; this file is kept as the R1-era record.

## 1. Gate status

| Gate | Status | Blocker / owner |
|---|---|---|
| Source development (stages 1–11 plus research sprint) | Done on branch | none |
| CI on GitHub | **Never run**: account billing lock | Owner: resolve billing |
| Formal Mac qualification (`deploy/mac-validation.sh`, Docker, PostgreSQL 16, optional Keycloak) | Not run | Owner: start Docker, free disk, run (`MAC-DEVELOPMENT-HANDOVER.md`) |
| Release gates G1–G10 (`spec/RELEASE-AND-MIGRATION.md`) | Open | Owner and reviewers |
| Independent cryptographic review: hybrid construction, transcripts, compact presentation, separability (THREAT-MODEL §4) | Not started | External cryptographer |
| TLC run of `research/formal` (safe plus two negative controls) | Written, **not run** | Owner: allow running `tla2tools.jar` |
| ML-DSA implementation assurance (keyGen/sigGen vectors; FIPS 140-3 validated module if required by customers) | Open | Provider decision |
| KMS/HSM for issuer keys | Open | Provider decision |
| Fuzzing campaigns (nightly cargo-fuzz) | Targets exist, not run | Infrastructure |
| Load test on production-like hardware, with TLS and a proxy in front | Development k6 runs only | Infrastructure |
| Restore drill | Not run | Operations |
| IP review before disclosure (NOVELTY-ASSESSMENT §5) | Not started | Patent counsel |
| Name and trademark check ("QAuth"; namesake `qauth-labs/qauth`) | Flagged | Owner / counsel |
| Owner approval for merge, publish or deploy | Not given | Owner |

## 2. Claims that may be made publicly now (with owner approval)

Only as **development research results**, citing `BENCHMARK-RESULTS.md` and its hardware notes:

1. QAuth implements hybrid (Ed25519 AND ML-DSA-65) signed access tokens and hybrid per-request proof of possession. The proof covers method, exact URL, body digest and token, and uses a nonce consumed atomically with revocation in shared state.
2. In development measurements, the opt-in compact presentation reduces per-request authentication header bytes by about 62% against full QAuth v3 on HTTP/1.1 and HTTP/2 with default settings. Every per-request check is unchanged.
3. Replay across instances, payload tampering, stolen tokens, classical-only downgrade, use after revocation and database outages were all refused in the recorded experiments.

## 3. Claims that must not be made

- "Quantum-proof", "unbreakable", "certified", "FIPS validated", "production-ready", "world first", "first post-quantum OAuth".
- Any latency or throughput comparison without the security-difference column. For example, bearer tokens are faster because they do less.
- Any claim that the compact presentation helps on HTTP/2 with large HPACK tables. It does not: measured steady state is equal.
- "Formally verified": the TLA+ model is written, not checked, and it is a bounded abstraction anyway.

## 4. Commercial-readiness gaps beyond the gates

- Packaging and SDK publication are prepared (`scripts/package-native.sh`) but deliberately not published.
- No standard identifiers exist for the hybrid construction (G1 in PRIOR-ART-ANALYSIS). Interoperability with OAuth ecosystems therefore needs adapters, which the OIDC identity adapter already provides on the login side.
- Every request depends on the database, by design (fail-closed). A high-availability PostgreSQL deployment is mandatory, and its cost is part of the product.
