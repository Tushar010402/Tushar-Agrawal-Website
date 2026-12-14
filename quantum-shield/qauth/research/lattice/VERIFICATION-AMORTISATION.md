# Amortised ML-DSA-65 verification under a fixed issuer key (R3, Session B)

**Why this is the right thing to measure.** QAuth's resource gate verifies many tokens signed by the **same** issuer key. ML-DSA verification begins with work that depends only on the public key: expanding the matrix A from the 32-byte seed ρ by SHAKE-128 rejection sampling (k·ℓ = 30 polynomials for ML-DSA-65) and moving t1 into the NTT domain. Under a fixed key that work is identical every time. The Dilithium specification says so directly: *"If storage space is not a factor, then Â can be pre-computed and be part of the secret/public key"* (round-3 spec, §3.1). This is a **known technique** (prior-art class A); what was missing was a measurement on our actual candidate providers, and what it implies for an open owner decision.

## Experiment

`experiments/mldsa_verify_bench.rs`, ML-DSA-65, one fixed key and signature, four variants:

| Variant | What it does |
|---|---|
| `rustcrypto-cached` | `VerifyingKey::decode(pk)` **once**, then verify repeatedly |
| `rustcrypto-decode` | `VerifyingKey::decode(pk)` inside the loop (what our conformance harness does) |
| `pqclean-per-call` | `verify_detached_signature(sig, msg, pk)` — takes encoded key bytes each call |
| `libcrux-per-call` | `verify(key, …)` each call |

Method as in the R1/R2 benchmarks: interleaved random order each round, per-round mean over a batch of 32, 60 rounds, thread CPU time, three independent pinned sessions. Every variant must accept the signature before anything is timed. Host: AMD EPYC 9355 container, host load ~19.

## Results

Per-verification thread CPU, session 1 (p25–p75 in brackets):

| Variant | µs per verification |
|---|---|
| pqclean-per-call | **28.65** (28.59–28.73) |
| rustcrypto-cached | 37.34 (37.25–37.65) |
| libcrux-per-call | 47.26 (47.14–47.75) |
| rustcrypto-decode | 88.73 (88.60–91.81) |

Paired per-round ratios, median over three sessions (session-to-session spread ≤ 0.01):

| Ratio | Median | Reading |
|---|---|---|
| rustcrypto-cached / rustcrypto-decode | **0.42** | caching the decoded key removes **58%** of verification CPU |
| rustcrypto-cached / pqclean-per-call | 1.30 | RustCrypto, even cached, is 30% slower than PQClean uncached |
| libcrux-per-call / pqclean-per-call | 1.65 | |
| rustcrypto-decode / pqclean-per-call | 3.10 | decode-per-call is 3.1× the cost of PQClean |

## What follows

**1. The amortisation is real and large: 58% of verify CPU.** Within one library, hoisting the key decode out of the loop more than doubles throughput. Any code that decodes a verifying key per request is leaving that on the table — including our own R2 conformance harness (which is correctness tooling, so it does not matter there, but the pattern is easy to copy into hot paths).

**2. It does not change our provider decision — it argues against switching.** HANDOFF §0 carries an open owner decision: keep PQClean (`pqcrypto-mldsa`, which cannot run the deterministic ACVP keyGen/sigGen vectors) or move to RustCrypto/libcrux (which can, per R2's `CRYPTOGRAPHIC-CONFORMANCE.md`). The hoped-for answer was that RustCrypto would be at least as fast once amortised. It is not: **cached RustCrypto is still 1.30× the CPU of uncached PQClean**, and libcrux is 1.65×. Switching provider for full self-testability would cost roughly 30% of verification throughput at ML-DSA-65. That is now a measured trade rather than a guess, and the decision stays with the owner.

**3. For QAuth specifically, the win is already taken.** The compact presentation caches the *entire* verification result for a token on that instance — signatures, decryption and claim parsing — which strictly subsumes caching Â. Amortisation therefore only helps the first (full) verification of each token, and the measured R2 figures already credit the compact path with about −54% server CPU. **Honest conclusion: this optimisation offers QAuth little additional benefit, because the existing design already captures it and more.** It is reported because it bears on the provider decision, not because it is a product improvement.

**4. No batch verification is available for ML-DSA.** Unlike Ed25519, where batch verification is standard, ML-DSA verification is dominated by per-signature work (Az − ct1·2^d with a different z and c each time); Â is the only shareable part, and that is exactly the amortisation measured above. We found no mathematically justified batching beyond it, and do not claim one.

## Limits

- One machine, one microarchitecture (AMD Zen 5), release build, LTO. Ratios are stable across three sessions but a different target (ARM, or AVX-512 tuned builds) could move them; PQClean ships hand-optimised assembly for some targets, which would likely widen its lead.
- These are in-process verification costs only — no network, TLS or database — so they bound the achievable share of a real request, they do not predict end-to-end latency. R1 measured no end-to-end p95 gain from a comparable CPU saving.
- Development evidence. Not a qualification result, and not a reason to change a production dependency without the owner's decision and a full regression.
