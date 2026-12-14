# QAuth: consolidated security research and product-readiness report

**Date:** 2026-12-14. **Branch:** `qauth/security-hardening-20261213` (draft PR #1).
**Scope:** every verified finding from research sprints R1, R2 and R3, at its true evidence level, plus what stands between this work and a product.
**Status of the whole body of work: development research. Nothing here is qualified, released or deployed, and no production system runs any of it.**

This report consolidates; it does not replace. Sprint records stay where they are: `FINAL-RESEARCH-REPORT.md` (R1), `security-innovation/MASTER-PLAN.md` (R2), `lattice/` and `formal/TRANSACTION-WINDOW.md` (R3). Where a sprint claim was later corrected, the correction is reported here and not the original.

---

## 1. Evidence levels used in this report

A finding is only as good as how it was established, so each is tagged:

| Tag | Means |
|---|---|
| **Measured** | reproduced on at least two independent runs, with raw evidence committed |
| **Verified** | checked exhaustively by a model checker, within stated bounds |
| **Conformant** | passes an external authority's published test vectors |
| **Reviewed** | argued from source and specification, not executed |
| **Open** | not established |

"Qualified" appears nowhere below, because nothing has been.

---

## 2. What holds up

### 2.1 Correctness against external authorities — **Conformant**

- **ML-DSA-65 ACVP.** RustCrypto `ml-dsa` 0.1.3 and libcrux 0.0.13 pass the full NIST ACVP battery (keyGen, sigGen internal and external, sigVer). PQClean, the current provider, passes the empty-context vectors its API can run and interoperates 9/9 across all three. (`security-innovation/CRYPTOGRAPHIC-CONFORMANCE.md`)
- **RFC 10073 composite.** `id-MLDSA65-Ed25519-SHA512` verifies byte-exact against the official LAMPS test vector. The composite's ML-DSA half is non-separable to a generic verifier, at zero size cost. (`security-innovation/COMPROMISE-RESILIENCE.md`)

### 2.2 Two defects found and one fixed — **Measured** and **Verified**

**R2-F1, fixed.** Resource instances honoured issuer-key compromise only at their next successful keystore reload — and indefinitely if reloads kept failing. The TLA+ model had hidden this behind a global `keyOk`. Migration 0012 (`authorize_request_keyed`) moves the key-status check inside the atomic gate. An end-to-end A/B at a 3,600 s reload interval refuses in **0.2 s** with the fix and still accepts after 8 s without it. TLC agrees with an independently written checker on all five configurations. (`formal/KEY-PROPAGATION.md`)

**S4 and S9 in the separate transaction-authorization work, found, not yet fixed.** Session B's adversarial harness produced working counterexamples, each with a control proving it is not a harness artefact: a transaction authorized by approvers already deactivated, and an intent executing ~3.1 s after expiry with a receipt timestamp that hides it. Both have one cause — all checks run before the transaction and the lock, nothing is re-validated before the effect commits — and the window is widenable by anyone who can contend for the same lock. Findings are in the owner's local-only workspace; this branch carries status only.

**The fix for those two is not what it first appears, and that is a result in its own right — Verified.** `formal/TRANSACTION-WINDOW.md` model-checks every combination of mechanisms, after first reproducing both measured counterexamples. Re-checking inside the transaction with `FOR SHARE` closes approver validity and **still lets an expired intent execute**: the re-check passes, the clock reaches expiry, the write lands. A row lock can pin mutable state; nothing pins the clock, so the expiry predicate must sit inside the writing statement. The recommendation was corrected before it could be built.

### 2.3 Performance — **Measured**, and smaller than R1 claimed

Reproduced on Linux (AMD EPYC 9355), three pinned sessions, interleaved method. **Bytes and security properties were identical to R1 for all 14 profiles**; several CPU ratios were not:

| Comparison | R1 claim | Corrected | Verdict |
|---|---|---|---|
| compact / full | −57% | **−54%** | reproduces |
| compact / hybrid httpsig | −55% | **−53%** | reproduces |
| compact / same reference **with the same cache** | −29% | **−20%** | R1 overstated |
| full / hybrid httpsig | +6% faster | **parity** | R1 overstated |
| compact / PQ DPoP | −37% | **−21%** | R1 overstated |
| compact / PQ httpsig | −32% | **−21%** | R1 overstated |

Per-request bytes: compact 4,686 B against full 12,466 B (−62%), and against the security-closest reference 9,967 → 4,686 B (−53%). **The byte reduction is the real result; the CPU advantage is mostly caching**, which any design could adopt, and R1 overstated it in four places. (`LINUX-BENCHMARK-REPRODUCTION.md`)

**Amortised verification — Measured.** Caching the decoded ML-DSA-65 verifying key removes **58%** of verification CPU. But PQClean uncached (28.65 µs) still beats RustCrypto cached (37.34 µs) by 1.30× and libcrux by 1.65×. (`lattice/VERIFICATION-AMORTISATION.md`)

### 2.4 Platform — **Measured**

All 8 PostgreSQL integration suites pass on PostgreSQL 16 (first PG16 run of this branch), plus 54 library tests, 5 conformance vectors and 11 property tests. A SIGTERM shutdown panic in two binaries was found and fixed. Clippy has not been run on that toolchain.

---

## 3. Negative results, preserved

These cost real effort and are kept deliberately, because they constrain what may be claimed.

1. **No end-to-end latency gain.** R1's two-instance harness showed no p95 improvement from the compact path. In-process CPU savings did not survive the network.
2. **Parameter tuning offers nothing.** The split between polynomial degree and module rank does not move the core-SVP estimate at all; the modulus is the dominant lever and is already at its practical floor; and no candidate in a 512-point grid beats the standardised ML-KEM sets once the designers' own decryption-failure target is enforced. HA1 and HA2 rejected. The track is **closed**. (`lattice/LATTICE-FOUNDATIONS.md`)
3. **A frontier without the failure constraint is an artefact.** The first version of that sweep "beat" every standardised set because it ignored decryption-failure probability. Caught and corrected.
4. **No batch verification for ML-DSA.** Unlike Ed25519, per-signature work dominates and only the matrix is shareable — which is exactly the amortisation already measured. No mathematically justified batching was found, and none is claimed.
5. **The amortisation does not help QAuth.** The compact presentation already caches the whole verification, which subsumes it.
6. **An ℓ2 relaxation of the MSIS side gave nonsense** and was discarded rather than reported. The MSIS estimate is not reimplemented; published numbers are used.

### Corrections made to previously committed claims

| Claim | Status |
|---|---|
| Four R1 CPU ratios (§2.3) | **Corrected** after Linux reproduction |
| "δ(β) < 1 is impossible, which no lattice basis can achieve" | **Retracted.** δ < 1 merely means a vector shorter than vol^(1/d); it is the normal case for the uSVP lattices the estimator is about, where the planted vector gives δ = 0.9982–0.9999. Finding δ < 1 *is* the attack. The practical conclusion was unaffected, but the reasoning was wrong and the wrong reasoning was the more striking one |
| "Re-check with `FOR SHARE` closes the window" | **Corrected** by model checking before it was built (§2.2) |

---

## 4. Product readiness

**Verdict: not ready for launch or commercial use.** The design works and is measurable; the gates below are what stand in the way. Rows marked ✓ have moved since R1's assessment.

| Gate | Status | Owner |
|---|---|---|
| Source development, stages 1–11 | Done on branch | — |
| TLC run of the formal models | ✓ **Done** (R2, R3; 5 + 12 configurations) | — |
| Benchmarks reproduced on clean hardware | ✓ **Done**, with four corrections | — |
| ML-DSA conformance gap | ✓ **Closed and decided**: PQClean retained, cost of switching measured at ~30% verification throughput | — |
| PostgreSQL 16 integration | ✓ **Done** | — |
| CI on GitHub | **Never run**: account billing lock | Owner |
| Formal Mac qualification (`deploy/mac-validation.sh`) | Not run | Owner |
| Release gates G1–G10 | Open | Owner, reviewers |
| **Independent cryptographic review** of the hybrid construction, transcripts and compact presentation | **Not started** | External cryptographer |
| S4/S9 fixes, then re-validation | Fix specified and model-checked; **not implemented** | Session A, then Session B |
| KMS/HSM for issuer keys | Open | Provider decision |
| Fuzzing campaigns | Targets exist, not run | Infrastructure |
| Load test on production-like hardware with TLS | Development runs only | Infrastructure |
| Restore drill | Not run | Operations |
| Clippy on the Linux toolchain | Component not installed | — |
| IP review before any disclosure | Not started | Patent counsel |
| Name/trademark check ("QAuth"; namesake `qauth-labs/qauth`) | Flagged | Owner, counsel |
| Owner approval to merge, publish or deploy | **Not given** | Owner |

The single largest gap is unchanged from R1 and is not closable from inside this project: **no independent cryptographer has reviewed the hybrid construction.** Everything in §2 is self-assessment by the people who built the thing, however carefully evidenced.

---

## 5. What may and may not be said publicly

**May be said**, with owner approval and cited as development research: that QAuth implements hybrid Ed25519 + ML-DSA-65 tokens and per-request proof of possession; that the compact presentation cuts per-request authentication bytes by **53% against the security-closest reference** (hybrid httpsig, 9,967 → 4,686 B), and by 62% in-process / 61% on the wire against QAuth's own full presentation. Cite the 53% figure by preference: the larger numbers are measured against weaker baselines, and quoting the best of them without that context is the kind of claim this report exists to prevent; that conformance against ACVP and RFC 10073 vectors is demonstrated; and that two defect classes were found by its own adversarial and formal work and one is fixed.

**May not be said:** that it is faster end to end (it is not); that it is quantum-safe as a product (it is an experimental implementation of standardised primitives); that any of it is qualified or production-ready; that the lattice work improves on standardised parameters (it does not, and says so); or anything about the local-only transaction and session work beyond its status.

---

## 6. Recommended next steps

1. **Session A implements the corrected S4/S9 fix**; Session B re-runs the harness unchanged, both controls included. (Specified and model-checked; the only item here with no external dependency.)
2. **Owner resolves the GitHub billing lock** so CI has ever run.
3. **Owner commissions independent cryptographic review.** Nothing else moves the readiness verdict as much.
4. **Owner decides on IP** for the local-only work, which currently blocks consolidating it into this record at all.
5. Infrastructure gates — fuzzing, production-like load, restore drill — in whatever order suits.

Lattice parameter work is closed and should not be reopened without a specific hypothesis; the measured leverage is at the implementation level, not the parameter level.
