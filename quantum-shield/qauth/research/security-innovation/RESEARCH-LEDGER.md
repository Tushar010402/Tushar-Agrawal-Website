# Research ledger

| Date | Step | Result |
|---|---|---|
| 2026-12-14 | Fetched branch at `4968809`. Repository visibility checked | **PUBLIC**. R1 material (including the compact presentation) is already disclosed. Disclosure split adopted (MASTER-PLAN) |
| 2026-12-14 | TLC run on `research/formal` (owner-requested; official `tla2tools.jar`, SHA-256 recorded) | Safe configuration: no error, 144,896 distinct states, depth 13. Non-atomic control violates S2 and (replay-only configuration) S1. Cache-ignores-key control violates S3. Evidence in `RAW-EVIDENCE/formal/` |
| 2026-12-14 | ACVP conformance (X-C1): keyGen, sigGen (internal+external), sigVer for ML-DSA-65 against RustCrypto ml-dsa 0.1.3, libcrux 0.0.13, PQClean 0.1.2 | RustCrypto and libcrux: full battery PASS (keyGen 25, sigGen 15+15, sigVer 15 each). PQClean: empty-context vectors it can run PASS; 9/9 interop pairs accept. OVERALL PASS. Closes the R1 ML-DSA conformance gap (sigGen/keyGen now covered). `CRYPTOGRAPHIC-CONFORMANCE.md` |
