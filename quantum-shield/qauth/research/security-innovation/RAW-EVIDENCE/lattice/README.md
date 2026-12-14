# Raw evidence: lattice parameter study and verification benchmark (R3)

Unedited outputs of the R3 Session B experiments. Analysis and interpretation live in
`../../../lattice/LATTICE-FOUNDATIONS.md` and `../../../lattice/VERIFICATION-AMORTISATION.md`;
the scripts that produced them are in `../../../lattice/experiments/`.

| File | Produced by | Contents |
|---|---|---|
| `sweeps.json` | `experiments/sweeps.py` | E2-E6: degree/rank splits at fixed dimension, dimension scaling, modulus sweep, noise sweep, unconstrained frontier |
| `frontier.json` | `experiments/frontier.py` | 512 Kyber-style candidates with MLWE bits, sizes and exact decryption-failure probability; the constrained Pareto front |
| `bkz-empirical.jsonl` | `experiments/bkz_empirical.py` | one record per (dimension, trial, block size): root-Hermite factor achieved by fplll BKZ on a random q-ary lattice |
| `mldsa-verify-s{1,2,3}.json` | `experiments/mldsa_verify_bench.rs` | three independent pinned sessions of the interleaved ML-DSA-65 verification benchmark |

Environment: isolated Linux research host (AMD EPYC 9355 container, 16 vCPU, Ubuntu),
Python 3.12.12, NumPy 2.5.5, fpylll 0.6.4, rustc 1.100.1 release+LTO.
All CPU: the host GPU was fully occupied by an unrelated production workload for the
whole session and none of these experiments is GPU-shaped.

Scope: public synthetic parameters and toy lattice instances only. `bkz-empirical.jsonl`
covers block sizes up to 60 in dimension up to 150, which is far below any standardised
parameter set; it is a check of the cost model at the bottom edge of its domain and is
not evidence about ML-KEM or ML-DSA security.
