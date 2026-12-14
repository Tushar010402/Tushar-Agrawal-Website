# Competitive matrix

**Sources:**
- Standards properties: `PRIOR-ART-ANALYSIS.md` (citations `[n]` refer to `sources/prior-art-notes.md`).
- Sizes and refusals: `research/data/sizes.json` (harness `rust/examples/research_sizes.rs`).
- CPU timings: `BENCHMARK-RESULTS.md` §4.

All profiles authenticate the same synthetic payment request (`POST`, 95-byte JSON body) on the same machine.

## 1. Security properties

✔ = provided and enforced in the reference profile.
◐ = optional in the standard (the profile enforces it).
✘ = not provided.

| Profile | PQ signature | Hybrid | Per-request PoP | Body bound | Exact query bound | Replay refused (shared state) | Token claims confidential | Standard status |
|---|---|---|---|---|---|---|---|---|
| Bearer JWT (EdDSA / ES256) [2][7] | ✘ | ✘ | ✘ | ✘ | ✘ | ✘ | ✘ | Standard |
| DPoP EdDSA / ES256 [9] | ✘ | ✘ | ✔ | ✘ (by design) | ✘ (`htu` excludes query) | ◐ (jti optional, often unshared) | ✘ | Standard |
| mTLS-bound JWT [10] | ✘ (until ML-DSA certs in TLS) | ✘ | channel-bound | in-channel only | in-channel only | ✘ above TLS | ✘ | Standard |
| HTTP Message Signatures + Content-Digest, EdDSA [11][12][17] | ✘ | ✘ | ✔ | ✔ | ✔ | ◐ (GNAP: nonce SHOULD) | ✘ | Standards (OAuth profile draft) |
| Bearer JWT ML-DSA-65 [22] | ✔ | ✘ | ✘ | ✘ | ✘ | ✘ | ✘ | RFC 9964 |
| PQ DPoP, ML-DSA-65 (experimental reference) | ✔ | ✘ | ✔ | ✘ | ✘ | ◐ | ✘ | Components standard; combination not specified |
| Hybrid DPoP reference (Ed25519 ‖ ML-DSA-65) | ✔ | ✔ (AND) | ✔ | ✘ | ✘ | ◐ | ✘ | **No identifier** [25a] |
| PQ httpsig ML-DSA-65 + Content-Digest | ✔ | ✘ | ✔ | ✔ | ✔ | ◐ | ✘ | IANA `ml-dsa-65` (C2SP) [13] |
| Hybrid httpsig reference (two RFC 9421 signatures) | ✔ | ✔ (AND) | ✔ | ✔ | ✔ | ◐ | ✘ | Components standard; hybrid not specified |
| **QAuth v3 (full or compact)** | ✔ | ✔ (AND, fixed by version) | ✔ | ✔ | ✔ | ✔ mandatory, atomic with revocation, shared | ✔ (XChaCha20-Poly1305) | Experimental, own spec |

**Harness verification** (each profile against its own server):

| Profile | Own request | Exact replay | Tampered body |
|---|---|---|---|
| All profiles | accepted | — | — |
| Profiles with a replay set | — | refused | — |
| Bearer and mTLS profiles | — | accepted (no replay set) | — |
| httpsig and QAuth profiles | — | — | refused |
| Bearer, DPoP and mTLS profiles | — | — | accepted (by design) |

## 2. Per-request authentication bytes

The table shows authentication header field lines only. Values in bytes; HPACK uses the RFC 7541 encoder with Huffman coding.

| Profile | HTTP/1.1 | HTTP/2 first request | HTTP/2 next, 4 KiB table (default) | HTTP/2 next, 64 KiB table |
|---|---|---|---|---|
| bearer-jwt-eddsa | 580 | 457 | 1 | 1 |
| bearer-jwt-es256 | 580 | 458 | 1 | 1 |
| dpop-eddsa | 1,131 | 903 | 376 | 376 |
| dpop-es256 | 1,193 | 948 | 427 | 427 |
| mtls-bound-jwt-eddsa | 667 | 527 | 1 | 1 |
| httpsig-digest-eddsa | 966 | 758 | 201 | 201 |
| bearer-jwt-mldsa65 | 4,912 | 3,918 | 3,918 | 1 |
| pq-dpop-mldsa65 | 13,213 | 10,622 | 10,622 | 6,631 |
| hybrid-dpop-reference | 13,473 | 10,843 | 10,828 | 6,764 |
| pq-httpsig-digest-mldsa65 | 9,624 | 7,747 | 7,734 | 3,697 |
| hybrid-httpsig-digest-reference | 9,967 | 7,999 | 7,999 | 3,894 |
| **qauth-v3-full** | **12,466** | **9,947** | **9,933** | **3,619** |
| **qauth-v3-compact** | **4,686** | **3,723** | **3,726** | **3,621** |

**Reading the table:**

- **Bandwidth, PQ profiles over HTTP/1.1 and default HTTP/2.** QAuth compact is the smallest PQ-signed proof-of-possession profile:
  - −62% against full QAuth;
  - −53% against hybrid httpsig;
  - −65% against hybrid DPoP;
  - −51% against PQ-only httpsig.
- **Why DPoP is large.** DPoP-style designs resend the client public key in every proof (2.6 KB for ML-DSA-65). This is the largest avoidable cost.
- **HTTP/2 with a 64 KiB table.** QAuth full, QAuth compact and hybrid httpsig converge at about 3.6–3.9 KB. The fresh per-request signature (about 3.4 KB for Ed25519 + ML-DSA-65) is the floor for any per-request hybrid PoP design.
- **No PQ profile approaches classical sizes.** Classical DPoP is about 1.1 KB per request, against about 4.7 KB for QAuth compact.

## 3. Server verification CPU (in-process, excluding database)

Full table and method: `BENCHMARK-RESULTS.md` §4a (interleaved thread CPU, 150 rounds; absolute values inflated by background load). Paired median ratios:

| Pair | Ratio |
|---|---|
| QAuth compact / QAuth full | 0.43 |
| QAuth compact / hybrid httpsig | 0.45 |
| QAuth compact / hybrid httpsig with the same cache | 0.71 |
| QAuth full / hybrid httpsig | 1.06 |
| QAuth compact / ML-DSA-65 DPoP | 0.63 |
| QAuth compact / classical EdDSA DPoP | 1.26 |

## 4. Where QAuth wins, ties and loses

| Comparison | Outcome |
|---|---|
| Against PQ and hybrid DPoP | **Wins** on bytes (−65%) and on enforced properties (body, query, shared replay) |
| Against hybrid httpsig (security-closest) | **Wins** on HTTP/1.1 and default-HTTP/2 bytes (−53%). **Ties** with a 64 KiB HPACK table. In-process CPU is 0.45×, mostly from caching that httpsig can also adopt (0.71× against the cached control). No end-to-end latency difference was measured for QAuth's own modes |
| Against classical profiles | **Loses** on bytes and CPU, as every PQ design does. Wins on post-quantum resistance |
| Against mTLS | Different layer. mTLS amortizes authentication per connection but breaks at TLS-terminating proxies and has no body or replay binding above TLS |
