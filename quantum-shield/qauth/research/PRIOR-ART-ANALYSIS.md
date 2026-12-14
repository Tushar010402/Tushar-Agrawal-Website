# Prior-art analysis

**Date:** 2026-12-14.

**Sources:** `research/sources/prior-art-notes.md`, a cited survey with 76 references. Every source was opened or quoted from a search snippet; snippet-only and unverified facts are labelled there. Bracketed numbers `[n]` refer to that file's reference list.

**Limits:**
- This is a technical survey, not a systematic literature review.
- The patent part is a keyword screen, not a freedom-to-operate opinion.

## 1. Standards landscape (as of December 2026)

| Area | Status | QAuth relevance |
|---|---|---|
| OAuth 2.0 / OIDC (RFC 6749, 6750, 7636, OIDC Core, RFC 9700 BCP) | Mature. RFC 9700 says sender-constrained tokens SHOULD be used, naming DPoP and mTLS [5] | QAuth is sender-constrained by design |
| DPoP (RFC 9449) | Standard. Signs `htm`, `htu` without query, `iat`, `jti`, `ath`. **Body not covered** ("intentional design decision"). jti tracking is optional, and shared state "may not always be feasible". The public JWK is in every proof [9] | QAuth covers the body and exact query, and requires shared atomic nonce consumption |
| mTLS-bound tokens (RFC 8705) | Standard [10] | No per-request signature. Its PQ strength depends on ML-DSA certificates in TLS, still in the RFC Editor queue [25] |
| HTTP Message Signatures (RFC 9421) + Content-Digest (RFC 9530) | Standards [11][12]. The IANA registry lists `ml-dsa-44/65/87` from a C2SP spec. **No hybrid algorithm** [13] | Closest generic building blocks |
| OAuth + HTTP signatures | `draft-richer-oauth-httpsig-03`, an individual draft, not adopted [15] | No standardized OAuth hybrid PoP |
| GNAP (RFC 9635) `httpsig` | Standard [17]. Covers method, full URI, Content-Digest (required with a body), Authorization, `created`, `nonce` (SHOULD; unique "within a reasonably short time period") | **Closest standardized design** to QAuth's per-request PoP. Single algorithm, no hybrid, nonce not mandatory |
| WIMSE HTTP signatures | draft-09 in IESG evaluation [18]. Replay cache MAY; **not shared across validators** | Shows the ecosystem accepts unshared replay state |
| ML-DSA for JOSE/COSE | **RFC 9964** (May 2026, Proposed Standard): `ML-DSA-44/65/87`, `AKP` key type [21][22] | Pure ML-DSA tokens are now standard |
| Composite signatures | RFC 10073 (X.509 only) defines `id-MLDSA65-Ed25519-SHA512`: EUF-CMA if either component holds, **not SUF-CMA** [23][24]. The JOSE composite draft -07 has **no ML-DSA-65 + Ed25519** identifier [25a] | QAuth's exact pairing has no JOSE/COSE codepoint |
| Hybrid signature theory | RFC 9955 (Informational): separability spectrum. Plain concatenation is weakest [26][27] | Drives the QAuth v4 candidate in the threat model §4 |
| PQ TLS | RFC 10024 X25519MLKEM768 [30]. ML-DSA in TLS draft-06, RFC Ed Queue [25]. OpenSSL ≥ 3.5 ships ML-KEM and ML-DSA [31] | PQ transport confidentiality is a separate layer QAuth relies on |
| NIST | FIPS 203/204/205 final (Aug 2024). FIPS 206 (FN-DSA) **not final** [20][28] | ML-DSA is the only FIPS lattice signature option today |

## 2. Research and industry

**Research:**
- **Schardong et al., CANS 2022** [33]: first full-stack PQ OAuth/OIDC evaluation. It replaced TLS key exchange and JWT signatures. **No per-request PoP**, no hybrid tokens.
- **KEMTLS / AuthKEM** [35]: KEM-based authentication in TLS that avoids handshake signatures. This is the most promising route to amortizing PQ authentication cost per *connection*. It is orthogonal to application-layer PoP.
- **Cloudflare measurements** [38][39]: PQ signature bytes measurably slow handshakes, and middleboxes misbehave above roughly 10 KB added. This is the size problem QAuth faces per *request*, not per handshake.
- **QORE / Q-RAN (2025)** [41][42]: ML-DSA-signed OAuth tokens in 5G and O-RAN, with no HTTP request binding. Q-RAN claims SUF-CMA for a composite, which contradicts RFC 10073.

**Products** (verified mentions only):
- Pure ML-DSA token signing: AWS KMS, Google Cloud KMS, Descope (ML-DSA-44; moved session tokens out of cookies because of size), Authelia, authentik [45]–[50].
- **No vendor found** shipping hybrid-signed access tokens with per-request hybrid PoP. This means "not found", not "does not exist".

**Patents** (keyword screen, eight documents):
- IBM, PQ in TLS;
- Intel, hybrid signature hardware;
- PQCEE, quantum-secure proof added to classical signatures;
- CableLabs, quantum-safe PKI credentials;
- others listed in [68]–[74].

None of the documents read claims hybrid-signed access tokens bound per request to method, URL, body digest and nonce. A professional search is required before any filing or public novelty claim.

**Namesake:** a GitHub organisation `qauth-labs/qauth` appeared in search results with a "PQC-Signature" request field [75]. It was not opened. **Check this before using "QAuth" publicly**, for both trademark and prior-art reasons.

## 3. Classification of QAuth techniques

| Technique in QAuth | Classification | Closest prior art |
|---|---|---|
| Sender-constrained access tokens | Established | RFC 9449, RFC 8705, RFC 9700 |
| Per-request signature over method, exact URI, body digest and token | Established (GNAP httpsig, WIMSE) | RFC 9635 §7.3.1, RFC 9421, RFC 9530 |
| Mandatory nonce, consumed atomically with revocation in shared state across instances | **Engineering improvement** over optional or unshared replay caches | RFC 9449 §11.1, WIMSE draft-09 |
| Hybrid AND-composed signatures for tokens and request proofs | Established construction (combiners), **uncommon application** to HTTP PoP; no standard identifier | RFC 10073, RFC 9955, JOSE composite draft |
| Encrypted token claims (XChaCha20-Poly1305) | Established (JWE, PASETO local) | RFC 7516 |
| Token reference after first full presentation (compact presentation) | **Engineering improvement**. Related to reference tokens + introspection [53] and phantom tokens [55], but with no introspection round trip, and the request proof already commits to the token digest | RFC 7662, Curity phantom token |
| Client key-ID instead of per-request public key | Established (`keyid` in RFC 9421; DPoP is the outlier) | RFC 9421 |
| Caching immutable verification results, never decisions | Established practice in API gateways (JWT validation caches) | Gateway practice; no single citation |
| Hash-chained audit, restore fencing | Established | Transparency logs, database PITR practice |

## 4. Open problems the literature leaves unresolved

| # | Open problem | Source |
|---|---|---|
| G1 | No standard for hybrid PoP in OAuth; no JOSE identifier for ML-DSA-65 + Ed25519 | [9][15][17][18][25a] |
| G2 | **PQ signature size per HTTP request.** DPoP-style designs resend the public key on every request (+2.6 KB for ML-DSA-65); default HPACK tables (4 KiB) cannot index multi-KB tokens | [9][66][67] |
| G3 | **Per-request PQ verification cost.** No peer-reviewed measurement of hybrid ML-DSA PoP per API request was found | [40] |
| G4 | **Replay protection at scale is optional** in DPoP and WIMSE; no standard specifies an atomic shared nonce + revocation store | [9][18] |
| G5 | Hybrid separability and SUF-CMA are misunderstood in practice | [24][26][42] |
| G6 | Smaller PQ signatures (FN-DSA) are not yet standardized | [28] |

QAuth's experiments target **G2, G3 and G4** directly, and document **G1 and G5** as limitations (see `NOVELTY-ASSESSMENT.md` and `THREAT-MODEL.md`).
