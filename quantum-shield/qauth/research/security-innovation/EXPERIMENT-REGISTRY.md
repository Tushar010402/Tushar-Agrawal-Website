# Experiment registry

Each experiment is registered before it is run. The registration states what result would count against the hypothesis.

| ID | Hypothesis | Procedure | Evidence | Status |
|---|---|---|---|---|
| X-F1 | formal S1–S6 | TLC on MC-safe plus three negative controls | RAW-EVIDENCE/formal/ | done |
| X-C1 | H8 | ACVP ML-DSA-65 keyGen, sigGen and sigVer against candidate providers; cross-provider sign/verify | RAW-EVIDENCE/conformance/acvp-mldsa65.jsonl | **done, PASS** |
| X-B1 | HB1 | RFC 10073 composite against official LAMPS vectors; separability vs AND-composition | RAW-EVIDENCE/composite/ | **done**: verifier byte-exact; separability as predicted |
| X-A1 | HA1 | Core-SVP estimate reproducing published ML-DSA/ML-KEM figures, then parameter sweeps | RAW-EVIDENCE/lattice/ | registered |
| X-A1 | HA1 | Core-SVP estimator validated against both published spec tables, then sweeps of degree/rank/modulus/noise | RAW-EVIDENCE/lattice/sweeps.json | **done, HA1 REJECTED** |
| X-A2 | HA2 | Exact decryption-failure probability by direct convolution; DFP-constrained size/security frontier over 512 candidates | RAW-EVIDENCE/lattice/frontier.json | **done, HA2 REJECTED** |
| X-A3 | HA3 | Empirical root-Hermite factor of fplll BKZ vs the asymptotic model, dims 90-180, beta 2-60, 5 trials (220 records) | RAW-EVIDENCE/lattice/bkz-empirical.jsonl | **done**; within 0.2% at beta 50-60, underpredicts by 2.7-3.0% at beta 10, non-monotonic below ~50. Earlier impossibility argument retracted, see ledger |
| X-V1 | HV1 | Interleaved ML-DSA-65 verification: key-decode amortisation and three providers, 3 sessions | RAW-EVIDENCE/lattice/mldsa-verify-s*.json | **done, 58% saving; provider switch costs 1.30x** |
| - | - | **Lattice parameter track closed 2026-12-14.** No further sweeps; see RESEARCH-LEDGER | - | closed |
| X-F2 | HF2 | TLA+ model of the authorization-to-effect window; 6 mechanism combinations x 2 invariants, model-validated against two measured counterexamples | RAW-EVIDENCE/txn-window/ | **done**; re-check+FOR SHARE closes S4 but NOT S9; expiry must be tested in the writing statement |
