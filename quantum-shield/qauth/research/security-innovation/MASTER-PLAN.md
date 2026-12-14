# Security-innovation research: master plan

**Started:** 2026-12-14 from commit `4968809`.

**Baseline:** the R1 results in `research/FINAL-RESEARCH-REPORT.md`. Those results are the baseline, not a breakthrough.

## Disclosure rule (important)

The GitHub repository is **public** (verified 2026-12-14). R1 material, including the compact-presentation design, is therefore already public.

From this sprint on, work is split as follows:

| Kind of work | Where it goes |
|---|---|
| **Public-safe**: running established tools, conformance against published vectors, analysis of standardized parameters, standardized constructions | This branch |
| **Potentially patentable designs and code**: session authentication (track C) and the transaction authorization engine (tracks B and D) | A local-only git repository on the owner's Mac with **no remote**, until the owner designates an approved private workspace and makes the IP and disclosure decision. This directory records only that such work exists and its status, never its design |

## Tracks

| Track | Question | Disclosure | Status |
|---|---|---|---|
| 7 Formal | Do the safety properties hold in the model, and do the negative controls fail? Extend to compromise propagation, sessions, transactions | public | TLC executed (FORMAL-VALIDATION.md) |
| 8 Conformance | Can a maintained ML-DSA (and ML-KEM) implementation pass ACVP keyGen, sigGen and sigVer vectors, and interoperate with the current provider? | public | in progress |
| B-std | Remove the separability weakness using the **standardized** composite construction (RFC 10073 id-MLDSA65-Ed25519-SHA512) rather than a custom combiner | public | planned |
| A Lattice | Does any parameter choice give a defensible security/size/cost improvement over the standardized sets? | public | planned |
| C Session | Compact PQ-authenticated sessions with small per-request authenticators | **private** | planned |
| B/D Transactions | Compromise-resilient, exactly-once transaction authorization with independent approval | **private** | planned |
| 10 Benchmarks | Interleaved, repeated, load-monitored comparison | public (results for public profiles only) | planned |

## Method rules

- Every claim is backed by a recorded run in `RAW-EVIDENCE/`.
- Paired, interleaved measurements are used. Load average and free disk are recorded with every run.
- Negative results are reported.
- Experimental parameters and constructions never enter production QAuth.
- Never bypass the session permission policy. Report blockers exactly.
