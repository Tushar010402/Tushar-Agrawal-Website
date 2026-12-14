# Hybrid Post-Quantum Proof of Possession for HTTP APIs: Design, Compact Presentation and Measured Comparison

**Status:** working draft, development measurements, not peer reviewed. Do not distribute without owner approval (see `NOVELTY-ASSESSMENT.md` §5).

## Abstract

Post-quantum (PQ) signatures make sender-constrained access tokens expensive.
- An ML-DSA-65 signature is 3,309 bytes and its public key 1,952 bytes.
- Designs that sign each request, such as DPoP, resend the public key every time.
- Designs that combine a classical and a PQ signature ("hybrid") add both.

We present QAuth v3, an experimental protocol and open implementation, and make three contributions.

**1. A combined gate.** QAuth combines four mechanisms in one authorization gate on every request:
- hybrid (Ed25519 AND ML-DSA-65) signed, encrypted access tokens;
- a hybrid per-request proof of possession over the method, the exact target URL, a body digest and the token digest;
- single-use nonces consumed in shared PostgreSQL state;
- revocation, checked in the same atomic transaction as the nonce consumption.

**2. A compact presentation.** After one full verification, a client may send a 43-character token reference and a client key ID instead of the 5.2 KB token and the 2.6 KB public keys. The same proof stays valid, because the transcript already commits to the token digest. A miss is refused before the nonce is consumed, so the client can retry with the full token without signing again.

**3. A reproducible comparison.** We compare 14 authentication profiles on identical workloads, covering bearer, DPoP, mTLS-bound, HTTP Message Signatures, ML-DSA (RFC 9964) and hybrid references, including a control that applies the same verification cache to the closest alternative.

**Results.** On development hardware:
- Compact presentation reduces per-request authentication bytes by 62% against full QAuth and by 53% against a hybrid HTTP Message Signatures reference. This holds on HTTP/1.1 and on HTTP/2 with the default HPACK table.
- The advantage **disappears** on HTTP/2 with a 64 KiB HPACK table, where the fresh hybrid proof (about 3.4 KB) is the floor for every per-request hybrid design.
- Server verification CPU falls by 57% in process (paired, interleaved CPU-time measurement) and 19–29% end to end against full presentation. Most of that gain comes from caching immutable verification results, which a control shows other designs can also adopt.
- End-to-end experiments on two instances showed:
  - exactly one acceptance per replay race (8 copies);
  - refusal of tampered payments, stolen tokens and single-component proofs;
  - no acceptance that started after a revocation committed;
  - no acceptance during a database outage.

We report the negative results and the open questions alongside these findings: the hybrid construction's weak non-separability, and a formal model that has not yet been checked.

## 1. Introduction

The OAuth 2.0 Security BCP (RFC 9700) recommends sender-constrained tokens. The two standard mechanisms are DPoP (RFC 9449) and mTLS (RFC 8705). ML-DSA is now standardized:
- FIPS 204 defines the algorithm;
- RFC 9964 defines its use in JOSE and COSE.

Vendors have started signing tokens with ML-DSA (AWS KMS, Google Cloud KMS, Descope, Authelia, authentik). Moving proof of possession to PQ signatures raises three practical problems:

| Problem | Why |
|---|---|
| **Size** | The ML-DSA-65 public key in every DPoP proof adds about 2.6 KB. The default HPACK table (4 KiB) cannot index a multi-kilobyte token. Proxies commonly limit a single header field to 8 KB. |
| **Cost** | Every request needs a PQ signature verification. |
| **Assurance during the transition** | Hybrid signatures hedge against a break of either family, but no JOSE identifier exists for Ed25519 + ML-DSA-65. Separability and SUF-CMA properties are easy to misstate (RFC 9955, RFC 10073). |

Separately, the standards leave replay state optional:
- DPoP's jti tracking "may not always be feasible" with multiple servers.
- WIMSE does not require a shared replay cache.

## 2. Related work

See `PRIOR-ART-ANALYSIS.md` for full citations.

- **Closest standardized design.** GNAP's `httpsig` binding (RFC 9635) covers the method, full URI, Content-Digest, Authorization, `created` and `nonce`. It uses a single algorithm, and its nonce is a SHOULD.
- **OAuth HTTP-signature profile.** `draft-richer-oauth-httpsig-03` is an unadopted individual draft.
- **PQ OAuth/OIDC.** Schardong et al. (CANS 2022) evaluated PQ OAuth and OIDC without request binding.
- **KEM-based authentication.** KEMTLS and AuthKEM amortize PQ authentication per connection.
- **Size of PQ signatures on the wire.** Cloudflare's measurements quantify the handshake cost.
- **Reference tokens.** Reference tokens with introspection (RFC 7662) and the phantom-token pattern keep large tokens off the edge, but need an introspection round trip or a gateway.

## 3. Problem statement and goals

Authorize HTTP API requests so that each property below holds if **either** Ed25519 or ML-DSA-65 remains unforgeable:

| ID | Property |
|---|---|
| G-a | A stolen token is useless without the client keys |
| G-b | Any change to the method, URL or body invalidates authorization |
| G-c | Each authorization is single-use across every service instance |
| G-d | Revocation takes effect for every later request |
| G-e | Failures of the authoritative state deny rather than allow |

The goal is to minimize per-request bytes and CPU **without removing any per-request check**.

## 4. Architecture

Diagrams are in `PUBLIC-DEMO-GUIDE.md`; the normative description is in `spec/QAUTH-V3.md` and `spec/EXPERIMENTAL-COMPACT-PRESENTATION.md`.

**Token.** Wire version 0x03, a fixed key ID over both public keys, and claims encrypted with XChaCha20-Poly1305. The envelope is signed by Ed25519 and ML-DSA-65; both must verify.

**Request proof.** The proof is `version ‖ timestamp ‖ nonce ‖ σ_Ed25519 ‖ σ_ML-DSA-65`. Both signatures cover the same transcript, in this order:
1. the domain label `QAuth/hybrid-request/v3`;
2. the version, timestamp, nonce and client key ID;
3. the length-prefixed method and exact target URL;
4. the body-presence flag and `SHA-256(body)`;
5. `SHA-256(token)`.

**Gate.** Each request passes, in order:
1. token verification (full) or a cached-verification lookup (compact);
2. a live issuer key-window check;
3. time, tenant, grant and key-binding checks;
4. proof verification;
5. live policy evaluation;
6. `check_and_consume`, a single SECURITY DEFINER transaction that checks revocation and reserves the nonce for its acceptance window.

**Compact presentation.** The verifier keeps bounded per-process caches:
- token verifications, keyed by `SHA-256(token)` together with a validator fingerprint (issuer key ID, claims-key digest, issuer, audience, skew);
- client key sets, keyed by key ID.

Entries are inserted only after a fully successful authorization. Steps 2–6 run on every request.

## 5. Methodology

All measurements were taken on a shared development Mac with background load, so absolute times are noisy:

| Item | Value |
|---|---|
| CPU | Intel Core i9-9980HK, 8 cores / 16 threads |
| Memory | 32 GB |
| Operating system | macOS 26.6.2 |
| Toolchain | Rust 1.93.0, release profile with LTO |
| Database | PostgreSQL 14.18 (local throwaway cluster) |
| Load generator | k6 |
| Background load | load average about 7.5 during the runs |

We therefore compare within a session, and report several sessions.

**Profiles.** `rust/benches/common/profiles.rs` implements one profile per construction. Each profile has a client builder and a server verifier, with the same in-memory replay set for every PoP profile. The ES256 profiles use the pure-Rust RustCrypto `p256` crate. That crate is not performance-optimized, so its ES256 numbers are **not** representative of optimized ECDSA.

**Sizes.** We count HTTP/1.1 field lines. For HTTP/2 we use the RFC 7541 encoder with Huffman coding, measuring the first request and a second request with a fresh proof under 4 KiB and 64 KiB dynamic tables.

**End to end.** `research/experiments/run-e2e.sh` runs two release `qauth-http` instances on one database. It uses a sealed issuer keystore, a database policy source and a sealed client identity.

## 6. Results

### 6.1 Baseline reproduction

The baseline sizes reproduce exactly:

| Item | Size |
|---|---|
| Access token | 5,219 characters |
| Request proof | 4,531 characters |
| Client public keys | 2,646 characters |

Token validation measured 149 µs and proof verification 133 µs. The earlier reports were 121 µs and 150 µs. The differences are within the machine's session-to-session variation.

### 6.2 Bytes

See `COMPETITIVE-MATRIX.md` §2. The per-request authentication bytes (HTTP/1.1, then HTTP/2 with a 64 KiB HPACK table in the steady state) are:

| Profile | HTTP/1.1 | HTTP/2, 64 KiB table |
|---|---|---|
| QAuth compact | 4,686 B | 3,621 B |
| QAuth full | 12,466 B | 3,619 B |
| Hybrid httpsig | 9,967 B | 3,894 B |
| Hybrid DPoP | 13,473 B | 6,764 B |
| Classical DPoP (EdDSA) | 1,131 B | 376 B |

### 6.3 Server CPU (in process)

Paired, interleaved thread-CPU measurement: 150 rounds, every profile in random order each round. The table shows median per-round ratios with interquartile ranges (`BENCHMARK-RESULTS.md` §4a). An independent quiet-machine criterion session gave the same ratios to within 0.02.

| Ratio | Median (IQR) |
|---|---|
| QAuth compact / QAuth full | 0.43 (0.39–0.47) |
| QAuth compact / hybrid httpsig | 0.45 (0.42–0.50) |
| QAuth compact / hybrid httpsig with the same verification cache | 0.71 (0.67–0.76) |
| QAuth full / hybrid httpsig | 1.06 (0.97–1.15) |
| QAuth compact / ML-DSA-65 DPoP | 0.63 (0.59–0.69) |
| QAuth compact / classical EdDSA DPoP | 1.26 (1.14–1.37) |

The cached control shows that verification caching explains most of the gain. The remaining 29% is attributed to implementation overhead in the reference harness rather than to the protocol.

### 6.4 End-to-end

Two instances and one PostgreSQL database on one loaded host (`BENCHMARK-RESULTS.md` §5–6):

| Experiment | Result |
|---|---|
| k6, 12,000 requests | 100% authorized |
| Bytes on the wire | −61% with compact presentation (4,921 against 12,664 bytes per request) |
| Server CPU per request | −19% to −29% |
| p95 latency | **unchanged** (≈18–25 ms in both modes) |
| Replay races (8 copies, 25 rounds, full and compact) | exactly one acceptance each round |
| Payments demonstration | 21 of 21 cases as expected, including tampering, stolen tokens and single-component proofs |
| Revocation during load | 0 acceptances started after the commit; first refusal 1.04 ms after it |
| Database outage | 40 of 40 requests got 503 |
| Issuer-key compromise | cached verifications refused within the 1 s keystore reload interval |

## 7. Security analysis

See `THREAT-MODEL.md`. Goals G-a to G-e are enforced by the gate and exercised by tests and experiments. There is no proof.

The hybrid construction gives EUF-CMA if either component is secure. It does not rely on SUF-CMA: replay keys on the signed nonce, not on signature bytes. It offers only weak non-separability. A v4 should adopt composite-style labels so that each component commits to the other's algorithm and key.

The compact presentation accepts exactly the requests a full presentation of the same token would accept, as long as two conditions hold:
- the instance verified that token itself under the same validator fingerprint;
- the issuer key remains valid.

The argument (spec §5) needs independent review.

## 8. Limitations

- **Hardware.** Development hardware with background load. These are not production-like or datacenter measurements, and there is no TLS or proxy in the load path.
- **Comparison scope.** The comparison profiles are reference implementations written for this study. They are not the products of other vendors.
- **mTLS.** The mTLS profile models only the per-request work; handshake costs are not measured here.
- **Formal model.** The TLA+ model is written but not yet checked.
- **ML-DSA assurance.** ML-DSA conformance covers sigVer vectors only. The implementation is not FIPS 140-3 validated.
- **Database dependency.** Every request depends on the database by design, which makes its availability part of the system's availability.

## 9. Reproducibility

```bash
cd quantum-shield/qauth/rust
cargo bench --features postgres-state --bench v3_benchmarks          # baseline
cargo run --release --features postgres-state --example research_sizes > sizes.jsonl
cargo bench --features postgres-state --bench research_profiles      # comparison
python3 ../research/experiments/summarize_bench.py out.json <criterion outputs>
QAUTH_RUN_DISPOSABLE_FIXTURE=1 QAUTH_RESEARCH_PG_HOST=... QAUTH_RESEARCH_PG_PORT=... \
  QAUTH_RESEARCH_PG_OWNER=... bash ../research/experiments/run-e2e.sh
```

The raw outputs of this study are in `research/data/`.

## 10. Conclusion

The measurable advantage QAuth can defend today is narrow and concrete:
- **About 53–65% fewer per-request authentication bytes** than other per-request hybrid or PQ proof-of-possession designs on HTTP/1.1 and default HTTP/2, without weakening any per-request check.
- **A single gate that enforces properties the standards leave optional:** body binding, exact URL binding, and a mandatory shared nonce that is atomic with revocation.

The per-request hybrid signature remains the dominant cost. Reducing it further needs a different construction, such as KEM-established session keys. That would bring new cryptographic obligations and is future work.
