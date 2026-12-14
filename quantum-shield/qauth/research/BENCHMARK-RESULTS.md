# Benchmark and experiment results

**Date:** 2026-12-14. **Branch:** `qauth/security-hardening-20261213`. The code was measured at commit `96903f1`.

**Status:** development measurements on a shared developer machine. Not qualification, and not production-like.

Raw outputs are in `research/data/`. Every number below comes from those files.

## 1. Environment

| Item | Value |
|---|---|
| CPU | Intel Core i9-9980HK @ 2.40 GHz, 8 cores / 16 threads |
| Memory | 32 GB |
| OS | macOS 26.6.2 (25G83) |
| Rust | 1.93.0; release profile (`lto = true`, `codegen-units = 1`) |
| Crypto | `pqcrypto-mldsa =0.1.2` (PQClean, pure ML-DSA-65); `ed25519-dalek` 2 (`verify_strict`); `chacha20poly1305` 0.10; `p256` 0.14.0 (RustCrypto, pure Rust) for the ES256 baselines |
| Database | PostgreSQL 14.18, local throwaway cluster, loopback TCP |
| Load generator | k6 (version in `results.json`); Python 3 for orchestration |
| HPACK | Python `hpack` (RFC 7541 encoder, Huffman on) |

**Background load.** The machine was shared with unrelated workloads during every run: an iOS simulator's media analysis, Xcode builds and Chrome. Load averages ranged from about 3 to over 400 (recorded at the top of each raw file). Absolute times are therefore inflated and noisy. **Conclusions rest on within-session, paired comparisons.** Absolute values are reported for completeness only.

## 2. Baseline reproduction (`data/baseline-v3-bench.txt`)

| Item | Earlier report | This sprint (criterion median) |
|---|---|---|
| Access token (base64url) | 5,219 chars | **5,219** chars (exact) |
| Request proof (base64url) | 4,531 chars | **4,531** chars (exact) |
| Client hybrid public keys | — | 2,646 chars |
| Token validate | about 121 µs | 149 µs [148.5–149.8] |
| Proof verify (enrollment proof) | about 150 µs | 133 µs [131.8–134.3] |
| Token issue | — | 275 µs |
| Proof create | — | 222 µs |
| Hybrid key generation | — | 118 µs |
| Policy evaluate | — | 0.29 µs |

Sizes reproduce exactly. Times differ by up to about 20% in both directions, consistent with the machine's run-to-run variation.

## 3. Per-request authentication bytes (`data/sizes.json`)

See `COMPETITIVE-MATRIX.md` §2 for all 14 profiles.

| Profile | HTTP/1.1 | H2 first | H2 next (4 KiB) | H2 next (64 KiB) |
|---|---|---|---|---|
| qauth-v3-full | 12,466 | 9,947 | 9,933 | 3,619 |
| **qauth-v3-compact** | **4,686** | **3,723** | **3,726** | **3,621** |
| hybrid-httpsig-digest-reference | 9,967 | 7,999 | 7,999 | 3,894 |
| hybrid-dpop-reference | 13,473 | 10,843 | 10,828 | 6,764 |
| pq-httpsig-digest-mldsa65 | 9,624 | 7,747 | 7,734 | 3,697 |
| pq-dpop-mldsa65 | 13,213 | 10,622 | 10,622 | 6,631 |
| dpop-eddsa (classical) | 1,131 | 903 | 376 | 376 |

QAuth full breaks down by header as follows:

| Header | Bytes |
|---|---|
| Authorization (token) | 5,234 |
| Proof | 4,548 |
| ML-DSA-65 public key | 2,622 |
| Ed25519 public key | 62 |

QAuth compact breaks down as:

| Header | Bytes |
|---|---|
| Reference | 70 |
| Proof | 4,548 |
| Key ID | 68 |

**H1 (≥ 30% bandwidth reduction against QAuth v3):**
- **Met** on HTTP/1.1 (−62.4%) and on HTTP/2 with the default 4 KiB HPACK table (−62.6% first request, −62.5% steady state).
- **Not met** on HTTP/2 with a 64 KiB table (+0.1%). There the full presentation's repeated token and keys are indexed, and the fresh proof dominates both forms.

## 4. Server verification CPU, in process, excluding the database

**Method.** For each profile, the server performs full per-request verification of a freshly built request, including the same in-memory single-use replay check. QAuth profiles run the real library gate:

1. token validation with decryption;
2. binding;
3. hybrid proof over method, URL, body and token;
4. live policy;
5. replay.

### 4a. Interleaved, thread CPU time (primary result; `data/interleaved-session1.txt`)

> **R2 reproduction (2026-12-14):** on a quieter Linux EPYC host (`LINUX-BENCHMARK-REPRODUCTION.md`):
> - bytes reproduce exactly;
> - compact/full and compact/hybrid ratios reproduce (about 0.46);
> - compact vs the **equally cached** control is about 0.80, not 0.71;
> - compact vs ML-DSA-only PQ profiles is about 0.79, not 0.63–0.68.
>
> Use the Linux figures for those three comparisons.

**Setup:**
- 150 rounds;
- in each round, every profile in a fresh random order;
- 16 requests per sample;
- `CLOCK_THREAD_CPUTIME_ID`;
- load average 105–178 during the run.

| Profile | CPU p50 µs/request | CPU p95 |
|---|---|---|
| bearer-jwt-eddsa | 180.8 | 200.7 |
| mtls-bound-jwt-eddsa | 200.4 | 225.4 |
| bearer-jwt-mldsa65 | 274.6 | 305.6 |
| httpsig-digest-eddsa | 385.7 | 431.8 |
| dpop-eddsa | 422.2 | 472.9 |
| **qauth-v3-compact** | **527.9** | **585.5** |
| hybrid-httpsig-digest-reference-cached (control) | 741.5 | 820.0 |
| pq-httpsig-digest-mldsa65 | 780.9 | 862.4 |
| pq-dpop-mldsa65 | 841.5 | 924.5 |
| bearer-jwt-es256 † | 1,157.7 | 1,235.3 |
| hybrid-httpsig-digest-reference | 1,180.9 | 1,301.0 |
| hybrid-dpop-reference | 1,214.2 | 1,347.7 |
| qauth-v3-full | 1,230.2 | 1,368.7 |
| dpop-es256 † | 2,317.2 | 2,525.9 |

† ES256 uses the pure-Rust `p256` 0.14 crate, which is not performance-optimized. These rows do not represent optimized ECDSA.

Absolute values are about 3.5× higher than in quiet criterion session 1, because CPU frequency and SMT were contended. Paired ratios per round, which are robust to this:

| Pair | Median ratio (IQR) | Criterion session 1 (load 3.7) |
|---|---|---|
| compact / full | **0.43** (0.39–0.47) | 0.42 |
| compact / hybrid httpsig | **0.45** (0.42–0.50) | 0.44 |
| compact / hybrid httpsig **with the same cache** | **0.71** (0.67–0.76) | 0.70 |
| full / hybrid httpsig | **1.06** (0.97–1.15) | 1.06 |
| compact / hybrid DPoP | 0.43 (0.39–0.47) | 0.42 |
| compact / PQ DPoP (ML-DSA-65 only) | 0.63 (0.59–0.69) | 0.61 |
| compact / PQ httpsig (ML-DSA-65 only) | 0.68 (0.63–0.75) | — |
| compact / classical DPoP (EdDSA) | 1.26 (1.14–1.37) | 1.69 |

### 4b. Criterion sessions (`data/research-profiles-session{1,2,3}.txt`, summary JSON)

Three sequential sessions; load averages at start 3.7, 3.2 and 32.5. In sequential benchmarking, each profile is measured in its own time window, so load spikes hit profiles unequally:
- Session 2 put QAuth compact at 357 µs and full at 372 µs.
- Session 3 put compact at 202 µs and full at 835 µs.

These sessions are kept as raw evidence. Because of this weakness they are **not** used for ratios. The interleaved method in 4a was added for this reason.

### Interpretation

- **Compact against full: −57% server CPU** (ratio 0.43). The token's hybrid signature verification, decryption and parsing of 2.6 KB of keys are skipped on cache hits.
- **Compact against the strongest security-comparable reference, hybrid httpsig: −55%.** Most of this comes from verification caching. The same cache applied to hybrid httpsig (control) recovers most of the gap. Compact remains about 29% cheaper than the control, but both perform one Ed25519 and one ML-DSA-65 verification per request. The remaining difference is attributed to implementation overhead in the reference harness (signature-base string construction and parsing, JSON claim handling). **It is not claimed as a protocol advantage.**
- **Uncached full QAuth is about 6% more expensive** than hybrid httpsig (IQR 0.97–1.15). It also decrypts claims, evaluates live policy and parses client keys per request.
- **H2 (≥ 20% p95 improvement against a security-equivalent baseline):**
  - **Met in process** against hybrid httpsig as specified (p95 586 against 1,301 µs CPU).
  - **Not met** against a baseline given the same caching optimisation, where only implementation overhead remains.
  - End-to-end latency: §5.
- **PQ cost against classical.** Compact QAuth costs 1.26× classical EdDSA DPoP CPU in the interleaved run, 1.69× in criterion session 1. It is still 4.1× the bytes.

## 5. End-to-end load (k6; `data/e2e-results.json`)

**Setup:**
- two release `qauth-http` instances on one PostgreSQL 14 database (loopback);
- load sent to instance A only;
- k6 v1.2.1, 16 virtual users;
- 3,000 pre-signed synthetic payment requests per run, each with a fresh single-use proof (generated before the run; no signing inside k6);
- runs interleaved full → compact → full → compact;
- every request had to return 200: **12,000 of 12,000 passed**;
- load average 34–146 during the run.

| Run | Mode | req/s | p50 ms | p95 ms | p99 ms | Bytes sent/request | Server CPU ms/request | RSS after |
|---|---|---|---|---|---|---|---|---|
| 0 | full | 1,063 | 9.80 | 24.72 | 75.95 | 12,664 | 3.22 | 12.3 MiB |
| 0 | compact | 1,336 | 7.44 | 25.17 | 72.00 | 4,921 | 2.30 | 12.9 MiB |
| 1 | full | 1,476 | 7.74 | 17.69 | 34.78 | 12,664 | 2.96 | 14.1 MiB |
| 1 | compact | 1,528 | 7.78 | 18.00 | 37.43 | 4,921 | 2.40 | 14.2 MiB |

*Bytes sent/request* is the k6 `data_sent` total over requests: request line, all headers and the 95-byte body. *Server CPU* is the process CPU-time delta of instance A divided by requests, covering HTTP, gate, PostgreSQL client and logging.

**Findings:**

- **Bytes on the wire: −61%** (4,921 against 12,664 per request, both runs). This is the most robust end-to-end result.
- **Server CPU per request: −19% to −29%** (2.30 against 3.22 ms; 2.40 against 2.96 ms). The end-to-end gain is smaller than the in-process gain (−57%) because HTTP handling, the database round trip and JSON stay the same.
- **p95 and p99 latency: no improvement** (25.2 against 24.7 ms; 18.0 against 17.7 ms). Latency on this machine is dominated by the database transaction, client and server contention on one host, and background load. **H2 is not supported end to end.**
- Throughput: +26% in run 0, +4% in run 1. The variation between runs is larger than the effect, so no throughput claim is made.
- Memory: RSS stayed at 12–14 MiB with both caches enabled. No growth beyond noise across 12,000 requests.

## 6. Distributed security experiments (`data/e2e-results.json`)

Experiments ran against both instances sharing one database. Every expected outcome was asserted; any deviation aborts the run with `EXPERIMENT FAILURE`. The run completed, the audit chain verified intact (9 control-plane events), and the service logs contained no tokens, references or proofs.

**Payments demonstration: 21 of 21 cases as expected.**

| Case | Status |
|---|---|
| Authorized payment (full) | 200 |
| Exact replay, same instance / other instance | 401 / 401 |
| Modified amount / modified recipient | 401 / 401 |
| The unmodified request afterwards (nonce not spent by failures) | 200 |
| Stolen token with the attacker's keys / with the victim's public keys and the attacker's signature | 401 / 401 |
| Proof with the Ed25519 half zeroed, then the intact proof | 401, then 200 |
| Proof with the ML-DSA-65 half zeroed, then the intact proof | 401, then 200 |
| Compact presentation on the verifying instance | 200 |
| Compact presentation on the other instance | 401 `token_required` |
| Full retry with the **same** proof | 200 |
| That proof replayed on the first instance | 401 |
| Compact presentation with a modified amount | 401 |
| After logout: A full, A compact, B full, B compact | 401 ×4 |

**H3, distributed replay: supported.**
- 25 rounds × 8 simultaneous copies of one request, alternating instances A and B, for full and for compact presentation (400 requests).
- **Exactly 1 acceptance in every round**; all other copies got 401.

**H4, payload tampering: supported.** Every modified amount or recipient was refused, in full and compact presentation. The unmodified request was then accepted, which shows that refusals do not spend the nonce.

**H5, revocation under concurrent load: supported.**
- 480 pre-signed requests from 8 workers, alternating instances, one third in compact presentation.
- Logout was issued 0.8 s into the run (the request took 111 ms on the loaded machine).
- Results:
  - 367 requests were accepted before the logout committed.
  - **0 requests that started after the commit were accepted.**
  - 0 accepted requests were in flight across the commit.
  - The first refusal came **1.04 ms** after the commit returned.

**H6, fail-closed database outage: supported.**
- The PostgreSQL cluster was stopped with `pg_ctl stop -m immediate` while 40 pre-signed requests (2 instances × full and compact × 10) were sent.
- **40 of 40 got 503; 0 were accepted.**
- `/readyz` returned 503 on both instances.
- After restart, the first new request was accepted (pool probing discarded the dead connections).

**Key compromise with cached verifications.**
- Retiring the active issuer key with `--compromised` caused compact presentations to be refused within **1.01 s**, which is the keystore reload interval of 1 s.
- Full and compact presentations on both instances were then refused (401 ×4).

## 7. What was not measured

- **mTLS handshake cost.** It was not measured. The mTLS profile models only the per-request work.
- **TLS and proxy in front of the service.** The load path is loopback plain HTTP.
- **Multi-host scalability.** Two instances ran on one host; there was no network latency to the database.
- **Memory profile per request.** Only process RSS after load was recorded.
- **Quiet-machine runs.** None were possible during this sprint (see §1).
