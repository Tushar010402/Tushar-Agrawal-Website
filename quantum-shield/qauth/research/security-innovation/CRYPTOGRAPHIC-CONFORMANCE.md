# Cryptographic conformance (ML-DSA-65)

**Experiment X-C1.** Closes the ML-DSA conformance gap open since R1 (previously only sigVer vectors ran, against one provider).

## What ran

The harness in `conformance/` checks three ML-DSA providers against the published NIST ACVP vectors for **ML-DSA-65** (FIPS 204; `usnistgov/ACVP-Server` `master` @ `c719d09`, 2026-12-01; the `internalProjection.json` files carry expected results):

| Provider | Version | Role |
|---|---|---|
| `pqcrypto-mldsa` (PQClean) | =0.1.2 | **QAuth's current provider** |
| `ml-dsa` (RustCrypto) | =0.1.3 | pure-Rust candidate |
| `libcrux-ml-dsa` | =0.0.13 (`acvp` feature) | formally verified core |

## Results (`RAW-EVIDENCE/conformance/acvp-mldsa65.jsonl`)

| Suite | RustCrypto | libcrux | PQClean |
|---|---|---|---|
| keyGen (seed → pk, sk, exact bytes) | 25/25 | 25/25 | n/a¹ |
| sigGen internal, deterministic (exact signature) | 15/15 | 15/15 | n/a¹ |
| sigGen external, pure, deterministic (exact signature) | 15/15 | 15/15 | n/a¹ |
| sigVer external, pure (accept/reject = `testPassed`) | 15/15 | 15/15 | 1/1 (+14 out of scope)² |
| sigGen reference signatures, empty context (PQClean verifies) | — | — | 2/2 (+28 out of scope)² |
| **Cross-provider interop, external-pure, empty context** | **9/9 pairs accept, 3 message lengths** | | |

**OVERALL: PASS.**

¹ PQClean's `pqcrypto-mldsa` exposes only the detached sign/verify interface with no seed-derived keyGen and no injectable signing randomness, so it cannot be exercised against the deterministic keyGen and sigGen vectors directly.

² PQClean's detached interface uses an **empty context only**. Of the 15 ACVP external-pure sigVer vectors (contexts varied), 1 has an empty context (a negative "modified signature" case: PQClean correctly rejects it). The sigGen external-pure groups have 1 empty-context reference signature each (2 total): PQClean verifies both.

## Interpretation

- **RustCrypto `ml-dsa` 0.1.3 and libcrux 0.0.13 are fully ACVP-conformant for ML-DSA-65** across keyGen, sigGen (internal and external) and sigVer. Either is a credible replacement provider that can run the complete deterministic vector battery, which PQClean cannot.
- **PQClean (QAuth's provider) agrees byte-for-byte** with both ACVP-validated providers on the external-pure empty-context interface QAuth uses: all 9 signer→verifier pairs accept across three message lengths (0, 13 and 517 bytes), and PQClean reproduces the empty-context NIST vectors it can run.
- This is **test-vector conformance and cross-implementation interoperability, not FIPS 140-3 validation** of any module.

## Recommendation (for the provider decision, needs owner sign-off)

1. **Keep PQClean for now**: it is interoperable and its empty-context behaviour matches validated implementations.
2. **For a provider that can be self-tested against the full ACVP battery** (keyGen, sigGen, sigVer, deterministic), **RustCrypto `ml-dsa` or libcrux** are candidates. libcrux has a formally verified core; RustCrypto is pure-Rust and already in the dependency tree for the research benchmarks.
3. Any switch must preserve the hybrid key ID derivation and the exact wire bytes, and must re-run the QAuth conformance_vectors and full regression. Do not switch without the owner's decision (open item in HANDOFF §0).

## Limitations

- ML-DSA-44 and ML-DSA-87 were not run (QAuth uses only ML-DSA-65). The harness would cover them by removing the `is65` filter.
- Secret zeroization, constant-time behaviour and side channels are **not** tested here; they need separate tooling and review.
- A single ACVP vector set was used; NIST rotates vectors, and a provider should be re-tested on update.
