# Security assumptions (explicit)

| ID | Assumption | Used by | Basis | Validated by |
|---|---|---|---|---|
| SA1 | ML-DSA-65 is EUF-CMA under Module-LWE/SIS hardness at the FIPS 204 parameters | all hybrid signatures | FIPS 204, published cryptanalysis | assumption (not proven by us) |
| SA2 | Ed25519 is EUF-CMA classically; not post-quantum | all hybrid signatures | RFC 8032 | assumption |
| SA3 | AND-composition is EUF-CMA if either component is | token, proof | combiner theory; RFC 10073 §security | assumption plus review pending |
| SA4 | SHA-256 is collision-resistant (references, key IDs, transcripts) | compact presentation, key IDs | standard | assumption |
| SA5 | PostgreSQL executes `check_and_consume` atomically | replay and revocation | PostgreSQL transaction semantics | tests plus TLC (atomicity modelled as an assumption; the non-atomic control fails) |
| SA6 | Server clocks agree within the configured skew | freshness | operations | runbook |
| SA7 | Client private keys stay on the client | proof of possession | deployment | out of scope if violated |
| SA8 | The randomness source (OS CSPRNG) is sound; no deterministic test randomness in production | all | `rand`/`getrandom` | code review |
