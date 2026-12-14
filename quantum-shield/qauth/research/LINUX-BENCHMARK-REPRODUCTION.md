# R1 benchmark reproduction on Linux (R2-GPU, 2026-12-14)

**Purpose:** reproduce the R1 in-process results (`BENCHMARK-RESULTS.md` §4a) on different hardware, with less noise than the loaded Mac.

**Setup:**
- commit `d4ea481` (benchmark code unchanged since R1);
- `cargo run --release --features postgres-state --example research_interleaved -- 150 16`: the same method and parameters as R1;
- 3 independent sessions run concurrently, each pinned to its own core (`taskset -c 2|3|4`);
- host: AMD EPYC 9355 (2 sockets, SMT 2, 1.5–4.4 GHz), Linux 6.8, rustc 1.100.1, inside a 16-vCPU container;
- host-wide load average 21–22, from other tenants.

Raw output: `data/linux-r2/`.

## Bytes and security properties: identical

`research_sizes` gives the same per-request HTTP/1.1 authentication header bytes as R1 for all 14 profiles. Examples:
- compact: 4,686 bytes;
- full: 12,466 bytes;
- hybrid httpsig: 9,967 bytes;
- PQ DPoP: 13,213 bytes.

The same accept, replay-refused and body-tamper-refused outcomes hold for every profile. The −62% byte result of R1 therefore reproduces exactly.

## Paired server-CPU ratios (median per round; R1 vs Linux)

| Pair | R1, Mac, load 105–178: p50 (IQR) | Linux, 3 sessions: p50 each (pooled IQR) | Reading |
|---|---|---|---|
| compact / full | 0.427 (0.39–0.47) | 0.464 / 0.465 / 0.465 (0.462–0.466) | **reproduces**: −54% (R1: −57%) |
| compact / hybrid httpsig reference | 0.454 (0.42–0.50) | 0.463 / 0.470 / 0.463 (0.460–0.471) | **reproduces**: −53% |
| compact / hybrid httpsig **with the same cache** | 0.705 (0.67–0.76) | 0.800 / 0.815 / 0.800 (0.796–0.817) | **R1 overstated**: about −20%, not −29% |
| full / hybrid httpsig reference | 1.063 (0.97–1.15) | 0.997 / 1.010 / 0.996 (0.992–1.014) | parity, not +6% |
| compact / hybrid DPoP reference | 0.430 (0.39–0.47) | 0.459 / 0.466 / 0.457 (0.455–0.467) | reproduces: −54% |
| compact / PQ DPoP (ML-DSA-65 only) | 0.625 (0.59–0.69) | 0.784 / 0.798 / 0.781 (0.777–0.800) | **R1 overstated**: about −21%, not −37% |
| compact / PQ httpsig (ML-DSA-65 only) | 0.676 (0.63–0.75) | 0.789 / 0.803 / 0.786 (0.784–0.805) | **R1 overstated**: about −21%, not −32% |
| compact / classical EdDSA DPoP | 1.263 (1.14–1.37) | 1.081 / 1.143 / 1.118 (1.077–1.147) | the PQ premium is about +8–14%, not +26% |

## Absolute thread CPU per request on Linux (p50 µs, 3 sessions)

| Profile | p50 per session |
|---|---|
| bearer-jwt-eddsa | 26.2 / 25.9 / 25.5 |
| bearer-jwt-mldsa65 | 32.4 / 32.5 / 32.5 |
| httpsig-digest-eddsa | 53.5 / 53.2 / 52.9 |
| dpop-eddsa | 58.4 / 56.1 / 56.2 |
| **qauth-v3-compact** | **63.1 / 64.1 / 62.8** |
| hybrid-httpsig-digest-reference-cached | 78.9 / 78.6 / 78.5 |
| pq-httpsig-digest-mldsa65 | 80.0 / 79.8 / 79.9 |
| pq-dpop-mldsa65 | 80.4 / 80.3 / 80.5 |
| bearer-jwt-es256 † | 129.8 / 129.9 / 130.9 |
| **qauth-v3-full** | **136.0 / 137.7 / 135.0** |
| hybrid-httpsig-digest-reference | 136.4 / 136.4 / 135.6 |
| hybrid-dpop-reference | 137.5 / 137.6 / 137.5 |
| dpop-es256 † | 265.3 / 267.2 / 264.2 |

† Pure-Rust `p256`, not optimized (as in R1). The ranking is the same as R1's. Absolute values are about 8× lower than on the loaded Mac.

## Conclusions

- **Robust (reproduced):**
  - −62% authentication bytes;
  - about −54% server CPU for compact against full QAuth and against the hybrid httpsig/DPoP references;
  - full QAuth at CPU parity with hybrid httpsig.
- **Corrected:**
  - Against a reference given the **same verification cache**, compact saves about 20% CPU (R1: 29%). As in R1 this remainder is implementation overhead of the reference harness and **not** a protocol advantage.
  - Against **single-algorithm PQ** profiles (ML-DSA-65 only), compact saves about 21% (R1: 32–37%).
  - The PQ premium over classical EdDSA DPoP is about 8–14% CPU (R1: 26%), still with 4.1× the bytes.
- **R1's main caveats stand:** the CPU gain comes mostly from caching, which other designs can also adopt, and R1 measured no end-to-end p95 gain (§5; not re-run here, because k6 is not installed on the research host).

Limits: one host type; a container on shared hardware; in-process verification only, with no network, TLS or database in these numbers.
