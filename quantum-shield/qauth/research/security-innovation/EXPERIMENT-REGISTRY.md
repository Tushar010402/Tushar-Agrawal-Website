# Experiment registry

Each experiment is registered before it is run. The registration states what result would count against the hypothesis.

| ID | Hypothesis | Procedure | Evidence | Status |
|---|---|---|---|---|
| X-F1 | formal S1–S6 | TLC on MC-safe plus three negative controls | RAW-EVIDENCE/formal/ | done |
| X-C1 | H8 | ACVP ML-DSA-65 keyGen, sigGen and sigVer against candidate providers; cross-provider sign/verify | RAW-EVIDENCE/conformance/acvp-mldsa65.jsonl | **done, PASS** |
| X-B1 | HB1 | RFC 10073 composite against official LAMPS vectors; separability vs AND-composition | RAW-EVIDENCE/composite/ | **done**: verifier byte-exact; separability as predicted |
| X-A1 | HA1 | Core-SVP estimate reproducing published ML-DSA/ML-KEM figures, then parameter sweeps | RAW-EVIDENCE/lattice/ | registered |
