# QAuth research sprint: final report

**Date:** 2026-12-14. **Branch:** `qauth/security-hardening-20261213` (draft PR #1).

**Status:** development research. Not qualified, not released, not published.

## 1. Answer to the mission

**Is there a credible, reproducible, measurable advantage? Yes, a narrow one.** Two results hold up under the evidence collected.

### A1. Fewer bytes for post-quantum proof of possession

The opt-in compact presentation cuts per-request authentication bytes with **no per-request security check removed**:

| Comparison | Bytes per request | Change |
|---|---|---|
| Full QAuth, HTTP/1.1 | 12,466 → 4,686 | −62% |
| Full QAuth, end to end on the wire (k6) | 12,664 → 4,921 | −61% |
| Hybrid httpsig reference (security-closest) | 9,967 → 4,686 | −53% |
| Hybrid DPoP reference | 13,473 → 4,686 | −65% |
| ML-DSA-65 DPoP | 13,213 → 4,686 | −65% |

The gain holds on HTTP/1.1 and on HTTP/2 with the default HPACK table. **It does not hold on HTTP/2 with a 64 KiB HPACK table**, where every per-request hybrid design converges at about 3.6–3.9 KB.

### A2. One gate that enforces what the standards leave optional

Each request must pass all of:
- a hybrid (Ed25519 AND ML-DSA-65) signature;
- body and exact-URL binding;
- a mandatory nonce, consumed atomically with revocation in state shared by all instances.

Demonstrated end to end on two instances:

| Experiment | Result |
|---|---|
| Replay races | exactly one acceptance in every round |
| Tampered payments | all refused |
| Stolen tokens | all refused |
| Single-component proofs | all refused |
| Requests started after a revocation commit | none accepted |
| Database outage | 40 of 40 requests got 503 |
| Issuer-key compromise | cached verifications refused within the 1 s reload interval |

The survey found no standard or product that combines these properties.

## 2. What the evidence does not support (negative results)

| Hypothesis or claim | Outcome |
|---|---|
| A ≥ 20% p95 latency gain end to end | **Not observed.** k6 p95 was 18–25 ms in both modes on the loaded test host. Database and HTTP costs dominate |
| A CPU advantage intrinsic to the protocol | **Not established.** In-process verification CPU is 0.43× full QAuth and 0.45× hybrid httpsig. Against hybrid httpsig given the same verification cache it is 0.71×, and that remainder is attributed to harness implementation overhead. Caching is an optimisation any design can adopt |
| Uncached QAuth faster than the alternatives | **No.** Full QAuth is about 1.06× hybrid httpsig CPU. It does more work: claims decryption, live policy and key parsing |
| Post-quantum at classical cost | **No.** Compact QAuth is about 1.3–1.7× classical EdDSA DPoP CPU and 4.1× its bytes |
| Formal verification | **Not achieved.** The TLA+ model and its negative controls are written; running TLC was refused by the session permission policy |

## 3. Deliverables

| File | Content |
|---|---|
| `RESEARCH-PLAN.md` | Hypotheses, method, integrity rules, ledger |
| `PRIOR-ART-ANALYSIS.md`, `sources/prior-art-notes.md` | 76 cited sources, classification, open problems G1–G6 |
| `COMPETITIVE-MATRIX.md` | Properties, bytes (HTTP/1.1 and HPACK) and CPU ratios for 14 profiles |
| `BENCHMARK-RESULTS.md`, `data/` | Baseline reproduction, sizes, interleaved CPU, criterion sessions, k6 load, distributed security experiments |
| `THREAT-MODEL.md` | Adversaries, 14 threats with evidence class, hybrid resilience analysis, compact-presentation threats |
| `NOVELTY-ASSESSMENT.md` | Contribution classes, defensible and indefensible claims, IP and naming flags |
| `RESEARCH-PAPER.md` | Paper draft with abstract, related work, problem, method, architecture, results, limitations, reproducibility |
| `PUBLIC-DEMO-GUIDE.md` | Synthetic payments demonstration, architecture and sequence diagrams, how to run it |
| `LAUNCH-READINESS.md` | Gate-by-gate status. Verdict: not ready |
| `formal/` | TLA+ model, safe configuration, two negative controls |
| `experiments/` | Reproducible two-instance harness, k6 driver, benchmark summarizer |
| `spec/EXPERIMENTAL-COMPACT-PRESENTATION.md` | Normative description and security argument for the new mechanism |

**Code** (commit `96903f1`, plus the harness fix in the following commit):
- compact presentation in the library, the HTTP service and the client engine;
- synthetic payments route;
- comparison profiles, size and interleaved measurement tools.

**Development checks:**
- all 8 database integration tests, 79 library tests, plus bin, vector and property tests pass;
- clippy is clean on default, OIDC-adapter and all-features builds.

## 4. Security findings during the sprint

1. **Separability.** The hybrid construction offers only weak non-separability (RFC 9955). A v4 candidate is to add composite-style labels so that each component commits to the other's algorithm and key. This needs cryptographer review.
2. **SUF-CMA.** QAuth does not depend on it: replay keys on the signed nonce. This should be confirmed in review.
3. **Hashing overhead removed.** The gate derived the client key ID 3–4 times per request, about 15 µs each over 1,984 bytes. It now derives it once, and the validator fingerprint is computed at construction. No check changed.
4. **Harness defect found and fixed.** Issuer keys were generated before the tenant scope existed, and the key tool's error was hidden. The registry correctly refused to record the key, so nothing failed open.

## 5. Recommended next steps (in priority order)

1. **Owner:**
   - allow and run TLC on `research/formal` (three configurations);
   - clear the CI billing lock;
   - run formal Mac qualification.
2. **Review:**
   - independent cryptographic review: separability, transcripts, the compact-presentation equivalence argument;
   - patent counsel **before any public disclosure**, because publishing the branch or the paper affects patentability of the compact presentation;
   - name clearance (namesake `qauth-labs/qauth`).
3. **Engineering:**
   - repeat §4–5 measurements on a quiet, dedicated machine with TLS and a proxy in the path;
   - measure the mTLS handshake with ML-DSA certificates (OpenSSL ≥ 3.5);
   - add compact presentation to the Python, Go and TypeScript wrappers' public helpers;
   - prototype the v4 non-separability labels.
4. **Research:**
   - the per-request hybrid proof (about 3.4 KB) is now the floor;
   - lowering it needs a different construction, such as KEM-established request MAC keys bound to the hybrid identity, or FN-DSA when FIPS 206 is final;
   - either would need new cryptographic review.

## 6. Integrity statement

- Every number in these documents comes from a recorded run in `research/data/`.
- No benchmark was fabricated or selected for a favourable result. All three criterion sessions are kept, including the distorted ones, and the method weakness they revealed led to the interleaved measurement.
- No test was suppressed and no cryptographic verification was weakened.
- The compact presentation is opt-in and leaves every per-request authorization check in place.
- Nothing was merged, deployed or published.
