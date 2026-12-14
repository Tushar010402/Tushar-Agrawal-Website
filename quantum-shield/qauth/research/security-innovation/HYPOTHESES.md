# Hypotheses

| ID | Hypothesis | Falsified if | Track | Status |
|---|---|---|---|---|
| HA1 | A lattice parameter choice offers a better security/size/cost trade-off than the standardized ML-DSA sets at equal estimated security | Every experimental point is dominated by, or equal to, a standardized set under the same estimator | A | open |
| HB1 | The standardized composite (RFC 10073) gives strong non-separability for the ML-DSA component at negligible size cost (+0 bytes) and small CPU cost | Composite verification costs more than 10% over the current AND-composition, or it cannot be implemented with a conformant provider | B-std | open |
| HB2 | A defined single trust component (issuer, IdP, one device or one approver key) can be compromised without enabling execution of a high-risk transaction | Model or experiment shows execution with one compromised component | B/D (private) | open |
| HC1 | A PQ-authenticated session gives per-request authenticators ≤ 200 bytes that keep method, target and body integrity, distributed replay protection and live revocation | Authenticator > 200 B, or any of those properties lost | C (private) | open |
| HC2 | The session profile reduces bytes even with large HPACK tables, and reduces client and server per-request CPU, against compact QAuth | No reduction under a 64 KiB HPACK table, or CPU not reduced | C (private) | open |
| HD1 | Duplicate or concurrent execution requests produce at most one business effect, and revocation before execution prevents it | Any duplicate effect or post-revocation execution in races | D (private) | open |
| H8 | A maintained provider passes ML-DSA-65 ACVP keyGen, sigGen and sigVer, and interoperates with the current provider | Any vector failure or interop mismatch | 8 | **supported**: RustCrypto 0.1.3 and libcrux 0.0.13 pass the full battery; 9/9 interop with PQClean (CRYPTOGRAPHIC-CONFORMANCE.md) |
