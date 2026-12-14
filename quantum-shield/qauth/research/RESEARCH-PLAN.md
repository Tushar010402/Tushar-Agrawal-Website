# QAuth post-quantum authentication research plan and ledger

**Branch:** `qauth/security-hardening-20261213` (draft PR #1). The sprint started from commit `de28b4f`.

**Owner rules:**
- No merge, deployment or publication without owner approval.
- Development evidence is not qualification.
- Report negative results.

## Objective

Find, build and demonstrate at least one **measurable, reproducible** advantage of QAuth over the strongest comparable authentication designs. Security must not be weakened to get there.

## Hypotheses

| ID | Hypothesis | Target | Status |
|---|---|---|---|
| H1 | Per-request authentication bandwidth can be reduced by ≥ 30% against QAuth v3 without changing any security check | ≥ 30% | **Supported**: −62% on HTTP/1.1 and HTTP/2 with the default table. **Refuted** for HTTP/2 with a 64 KiB HPACK table: no gain |
| H2 | p95 authorization latency improves by ≥ 20% against a security-equivalent baseline | ≥ 20% | **Mixed.** In-process verification CPU p95 is 586 µs for compact against 1,301 µs for hybrid httpsig (−55%), but caching explains most of that (the control is 0.71×). **End-to-end p95 shows no improvement** (18–25 ms in both modes). Not supported end to end |
| H3 | Replay is rejected across multiple instances | exactly one acceptance | **Supported**: 50 races × 8 copies across 2 instances, exactly one acceptance each |
| H4 | Modified transaction payloads are rejected | 100% refused | **Supported** (full and compact) |
| H5 | Revocation is consistent under concurrent requests | 0 acceptances started after the revocation commit | **Supported**: 0 of 480; first refusal 1.04 ms after the commit |
| H6 | The system fails closed during database failure | 0 acceptances during the outage | **Supported**: 40 of 40 got 503 |
| H7 | QAuth has at least one measurable advantage over the strongest comparable alternative | one or more | **Supported, narrowly**: −53% per-request bytes against hybrid httpsig on HTTP/1.1 and default HTTP/2 with identical security checks; properties the standards leave optional are enforced. Ties on HTTP/2 with large HPACK tables |

## Method

1. **Prior art** (`PRIOR-ART-ANALYSIS.md`, `sources/prior-art-notes.md`): cited standards, papers, products and a patent screen.
2. **Baseline** (`rust/benches/v3_benchmarks.rs`): reproduce the published v3 micro-measurements on the same machine.
3. **Comparison harness** (`rust/benches/common/profiles.rs`): 14 reference profiles.
   - Each profile builds the authentication material for the same synthetic payment request.
   - Each server performs full per-request verification, including an identical in-memory single-use replay check.
   - The constructions follow RFC 7515/7519/7638/9449/8705/9421/9530/9964.
   - The hybrid references are labelled experimental.
   - A cached-token control isolates the effect of verification caching.
4. **Sizes** (`rust/examples/research_sizes.rs`): HTTP/1.1 field bytes, plus HPACK sizes with the RFC 7541 encoder (Python `hpack`) for the first request and the steady state.
5. **End-to-end experiments** (`research/experiments/run-e2e.sh`): two release `qauth-http` instances on one PostgreSQL database.
   - payments demonstration;
   - distributed replay races;
   - revocation under concurrent load;
   - database outage;
   - k6 load (p50/p95/p99, requests per second, server CPU per request, RSS);
   - issuer-key compromise with cached verifications.
6. **Formal model** (`research/formal/`): TLA+ state machine with two negative controls.
7. **Analysis:** threat model, novelty, paper, demonstration, launch readiness, final report.

## Integrity rules for this sprint

- Every number in the research documents comes from a recorded run. Raw outputs are in `research/data/`.
- Runs on a shared development Mac with background load are labelled as such. Ratios are taken within one session, and repeated sessions are reported, not just the best one.
- Comparisons state the security difference wherever the properties differ: bearer has no PoP, and DPoP does not cover the body.
- Nothing in the product path is weakened. Compact presentation is opt-in, and every live check stays per request.

## Ledger

| Date | Step | Result |
|---|---|---|
| 2026-12-14 | Branch at `de28b4f`, clean; disk 4.3 GiB free | start |
| 2026-12-14 | Prior-art survey (76 references) | RFC 9964 verified. Closest prior art is GNAP httpsig. No hybrid PoP standard. Namesake `qauth-labs/qauth` flagged |
| 2026-12-14 | Compact presentation implemented: library (`TokenPresentation`, `TokenVerificationCache`, `ClientKeyCache`), `qauth-http`, `qauth-client-v3`; payments demo route | Unit tests added (3) |
| 2026-12-14 | Size harness, 13 profiles | QAuth full 12,466 B against compact 4,686 B (HTTP/1.1). HPACK: compact advantage disappears with a 64 KiB table |
| 2026-12-14 | Baseline reproduction | Token 5,219 and proof 4,531 characters exactly. Token validate 149 µs, proof verify 133 µs (previously reported 121 and 150 µs; machine under background load) |
| 2026-12-14 | Gate profiling | Each key-ID derivation hashes 1,984 bytes (about 15 µs) and ran 3–4 times per request. Fixed: computed once per request; validator fingerprint stored at construction |
| 2026-12-14 | Cached-token control added (hybrid httpsig with a verification cache) | Isolates the caching effect from the protocol effect |
| 2026-12-14 | TLA+ model and configurations written | TLC execution refused by the session permission policy; pending owner run |
| 2026-12-14 | Threat model, prior-art analysis, compact-presentation spec | written |

| 2026-12-14 | Three criterion sessions (load 3–32) | Sequential timing windows are distorted by load spikes; kept as raw evidence only |
| 2026-12-14 | Interleaved thread-CPU method added (`research_interleaved`) | Paired ratios: compact/full 0.43, compact/hybrid httpsig 0.45, compact/cached control 0.71. Matches quiet criterion session 1 to within 0.02 |
| 2026-12-14 | Regression | 8 DB tests, 79 lib, bin, 5 vector and 11 property tests pass; clippy clean (default, oidc-adapter, all features); fmt clean. Committed `96903f1` |
| 2026-12-14 | e2e run 1 | Harness defect: issuer keys were generated before the tenant scope existed (the registry insert failed) and the error was hidden. Fixed the order and made the error visible |
| 2026-12-14 | e2e run 2 (two instances, load 34–146) | All experiments passed: demo 21/21, replay races 50/50 with exactly one acceptance, revocation 0 late acceptances, outage 40/40 got 503, key compromise refused in 1.01 s, k6 12,000/12,000 authorized. Bytes −61%, server CPU −19 to −29%, p95 unchanged. Audit chain intact; no secrets in logs |
| 2026-12-14 | Documents completed | BENCHMARK-RESULTS, COMPETITIVE-MATRIX, THREAT-MODEL, NOVELTY-ASSESSMENT, RESEARCH-PAPER, PUBLIC-DEMO-GUIDE, LAUNCH-READINESS, FINAL-RESEARCH-REPORT |
