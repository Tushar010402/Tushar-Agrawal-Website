# Novelty and differentiation assessment

**Date:** 2026-12-14.

**Inputs:** `PRIOR-ART-ANALYSIS.md` (cited survey), `BENCHMARK-RESULTS.md` (measurements), `THREAT-MODEL.md`.

**Standard of evidence:** a contribution is labelled **novel** only if the survey found no prior art for it, and even then only as "not found in a non-exhaustive search". Nothing here is a patentability or freedom-to-operate opinion.

## 1. Summary verdict

QAuth's strongest, evidence-backed position is **a complete, measured integration of things that exist separately**, not a new cryptographic idea:

1. hybrid (Ed25519 AND ML-DSA-65) signatures;
2. per-request proof of possession covering method, exact URL, body digest and token;
3. a mandatory nonce, consumed atomically with revocation in state shared by every instance;
4. a compact presentation that removes the size penalty of repeating post-quantum tokens and keys.

The survey found **no standard and no product** combining (1)–(3). It found **no peer-reviewed measurement** of hybrid ML-DSA proof of possession per API request (gap G3).

What QAuth does **not** have:
- a new primitive;
- a security proof;
- standard identifiers for its hybrid construction.

## 2. Contribution-by-contribution

| # | Contribution | Class | Evidence | Strongest comparable alternative | Measured difference |
|---|---|---|---|---|---|
| C1 | Hybrid per-request PoP with body binding and mandatory shared-state replay protection, in one gate | **Integration not found in surveyed standards and products** (components established) | e2e demo and distributed-replay experiments; unit, property and concurrency tests | GNAP httpsig (RFC 9635): single algorithm, nonce SHOULD; DPoP: no body, jti optional; WIMSE: replay cache MAY and unshared | Qualitative: properties the alternatives do not mandate (BENCHMARK-RESULTS §6) |
| C2 | Compact presentation: token reference plus client key ID, valid with the **same** proof because the transcript already commits to the token digest; misses refused before nonce consumption, so a retry needs no new signature | **Engineering improvement**. Related: reference tokens plus introspection (RFC 7662), phantom tokens, RFC 9421 `keyid` | Unit tests; e2e demo cases 11–14; size harness | Hybrid httpsig reference (closest security-equivalent construction) | HTTP/1.1: 4,686 B against 9,967 B (−53%); against full QAuth −62%. **HTTP/2 with a 64 KiB HPACK table: no advantage** (both about 3.6–3.9 KB) |
| C3 | Caching only immutable verification results, never decisions, with live key-window, time, policy, revocation and replay checks | **Established practice**, made explicit and tested | Unit tests; e2e key-compromise and revocation experiments | Hybrid httpsig **with the same cache** (control) | In-process CPU: compact is 0.45× hybrid httpsig, but 0.71× the **same design with the same cache**. End to end: −19 to −29% server CPU against full QAuth, **no p95 change**. Most of the gain comes from caching, **which any JWT design can adopt** |
| C4 | Fail-closed availability semantics with a pooled, deadline-bounded gate | Established | e2e database-outage experiment | — | No acceptances during the outage |
| C5 | Hybrid construction analysis: AND-composition, weak non-separability, no SUF-CMA dependence | Analysis of established theory (RFC 9955, RFC 10073) | THREAT-MODEL §4 | — | Identifies a v4 candidate: composite-style labels for strong non-separability |

## 3. Negative and qualifying results (reported, not hidden)

1. **HPACK refutes a universal bandwidth claim.** With a 64 KiB HPACK table, the repeated token and keys are indexed after the first request. Full and compact presentation then cost the same (about 3.6 KB per request). The irreducible floor is the fresh hybrid proof: 3,398 bytes raw, about 3.4 KB after Huffman coding.
2. **Caching is not unique to QAuth.** Hybrid HTTP Message Signatures with the same verification cache closes most of the CPU gap: the ratio moves from 0.45 to 0.71 (BENCHMARK-RESULTS §4a). The remaining in-process difference is implementation overhead (signature-base string construction and JSON handling in the reference harness), not a protocol property. It should not be claimed as a protocol advantage.
2a. **No end-to-end latency gain.** k6 p95 and p99 were unchanged between compact and full presentation (BENCHMARK-RESULTS §5). The database transaction and HTTP handling dominate request latency on the test host.
3. **Uncached full QAuth is not faster** than the hybrid httpsig reference. The paired ratio is 1.06 (IQR 0.97–1.15). It does more work: it decrypts claims, evaluates policy and parses 2.6 KB of client keys per request.
4. **Post-quantum costs dominate everything.** Every PQ profile is several times larger and slower than its classical counterpart. QAuth reduces the size penalty, but it does not remove the per-request proof cost.
5. **The formal model was not executed** in this sprint (permission). No property is model-checked yet.

## 4. Defensible public claims (after owner approval and review)

- "An open experimental protocol and implementation combining hybrid Ed25519 + ML-DSA-65 tokens with per-request hybrid proof of possession bound to method, URL and body, and single-use nonces enforced atomically with revocation across service instances."
- "An opt-in compact presentation that, in our development measurements, reduces per-request authentication header bytes by about 62% against full presentation (HTTP/1.1; HTTP/2 with default settings), with all per-request checks unchanged."
- "Measured comparison against bearer, DPoP, mTLS-bound, HTTP Message Signatures, ML-DSA-65 (RFC 9964) and hybrid reference profiles on identical workloads", with the hardware and uncertainty notes.

**Not defensible:** "first", "novel cryptography", "faster than DPoP" (classical DPoP is faster), "smaller than OAuth" (bearer tokens are smaller), "formally verified", "certified".

## 5. Intellectual property and disclosure

| Item | Assessment | Needed before public disclosure |
|---|---|---|
| C2, compact presentation | Possibly patentable as a method, but close prior art exists (reference tokens, introspection, phantom tokens, `keyid`). Public disclosure (publishing the repository or a paper) starts grace-period clocks in some jurisdictions and destroys novelty in others | Patent counsel review **before** the branch, paper or demo is made public, if protection is wanted |
| C1, integration | Combination claims are weak against the cited prior art (GNAP, DPoP, RFC 9421/9530, composite signatures) | Counsel opinion; professional prior-art search |
| Name "QAuth" | Namesake `qauth-labs/qauth` seen in search results, with a "PQC-Signature" feature | Trademark and name clearance |
| Third-party code | PQClean (`pqcrypto-mldsa`), RustCrypto, dalek: permissive licences | Licence audit (SPDX) is on the release-gate list |

**Flags for independent review:**
- cryptographic: separability and the v4 composite labels; compact-presentation equivalence argument; transcript design;
- patent: C2 and C1;
- trademark: the name.
