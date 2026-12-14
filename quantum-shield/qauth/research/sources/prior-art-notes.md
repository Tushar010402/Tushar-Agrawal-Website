# QAuth v3: prior-art and standards survey

Compiled 2026-12-14. Every factual bullet carries a citation [n] to the numbered reference list at the end. "Search snippet" means the fact was seen only in a web-search result summary, not on the opened page. "UNVERIFIED" means I could not confirm the fact from a primary source. Lines marked "Derived" are my own arithmetic from cited numbers.

This is a technical survey, not legal advice. The patent section is a quick, non-exhaustive screen.

---

## 1. OAuth / JOSE base standards

- **RFC 6749**, *The OAuth 2.0 Authorization Framework*, October 2012, Standards Track [1].
- **RFC 6750**, *The OAuth 2.0 Authorization Framework: Bearer Token Usage*, October 2012, Standards Track [2].
- **RFC 7636** (PKCE), September 2015, Standards Track [3].
- **OpenID Connect Core 1.0 incorporating errata set 2**, dated 15 December 2023 [4]. The page itself does not mention ISO/IEC publication; any ISO number is UNVERIFIED here.
- **RFC 9700**, *Best Current Practice for OAuth 2.0 Security*, January 2025, BCP 240 [5].
  - Section 2.2.1 says authorization and resource servers "SHOULD use mechanisms for sender-constraining access tokens." It names mTLS (RFC 8705) and DPoP (RFC 9449) as examples [5].
  - Section 4.10 says access tokens SHOULD be sender-constrained and audience-restricted. It accepts that architecture or performance concerns may prevent this in some deployments [5].
- **RFC 9207**, *OAuth 2.0 Authorization Server Issuer Identification* (the `iss` response parameter), March 2022, Standards Track [6].
- **RFC 7519** (JWT), May 2015, Standards Track [7].
- **RFC 7515** (JWS), May 2015, Standards Track [8].

## 2. DPoP (RFC 9449)

- **Status:** RFC 9449, September 2023, Standards Track [9].
- **Proof payload claims** [9]:
  - `jti`: unique identifier.
  - `htm`: the HTTP method.
  - `htu`: the target URI "without query and fragment parts".
  - `iat`: creation time.
  - `ath`: base64url SHA-256 of the access token. Required when an access token is presented.
  - `nonce`: required when the server has sent a `DPoP-Nonce`.
- **Proof header** [9]:
  - `typ` is `dpop+jwt`.
  - `alg` must not be `none` or a symmetric algorithm.
  - `jwk` carries the client public key in every proof and "MUST NOT contain a private key."
- **One proof per request:** "Each HTTP request requires a unique DPoP proof" [9].
- **Body is not covered.** Section 11.7: "DPoP does not ensure the integrity of the payload or headers of requests. The DPoP proof only contains claims for the HTTP URI and method, but not the message body or general request headers." The RFC calls this "an intentional design decision" [9].
- **Replay handling is time-bounded, and jti tracking is optional** [9]:
  - Section 11.1 says servers "MUST only accept DPoP proofs for a limited time after their creation."
  - Section 11.1 also says servers "can store the jti value of each DPoP proof". It calls a strict single-use check "very strong protection" but says it "may not always be feasible in practice, e.g., when multiple servers behind a single endpoint have no shared state."
  - The validation list in Section 4.3 has no jti check.
- **Comparison with QAuth v3:**
  - QAuth v3 adds a body hash, the exact URL including the query, a mandatory nonce store shared across instances, and a hybrid signature. DPoP has none of these as requirements [9].
  - DPoP sends the public key (`jwk`) in every proof. With ML-DSA-65 (1,952-byte public key [20]), that adds about 2.6 KB of base64url to every request. Derived: 1952 × 4/3 ≈ 2,603 characters.

## 3. OAuth mTLS (RFC 8705)

- **Status:** RFC 8705, February 2020, Standards Track [10].
- It defines the JWT confirmation member `x5t#S256`: a base64url SHA-256 hash of the DER-encoded client certificate, used to bind certificate-bound access tokens [10].
- Its post-quantum strength depends on ML-DSA certificates in TLS (see §6), which is still in the RFC Editor queue [25].

## 4. HTTP Message Signatures, Digest Fields, OAuth/GNAP/WIMSE profiles

### Base standards

- **RFC 9421**, *HTTP Message Signatures*, February 2024, Standards Track [11].
  - Section 7.2.2 (Signature Replay): signers should cover enough components to tell messages apart.
  - The `nonce` parameter lets "the verifier to detect replay of the signature itself."
  - `created` and `expires` limit how long a captured signature is useful.
  - Verifiers can force a fresh signature with `Accept-Signature` and a nonce of their choosing [11].
- **RFC 9530**, *Digest Fields*, February 2024, Standards Track [12].
  - It defines `Content-Digest` (integrity of message content) and `Repr-Digest`, plus `Want-*` negotiation [12].
- **ML-DSA in the HTTP Signature Algorithms registry:**
  - The IANA registry now lists `ml-dsa-44`, `ml-dsa-65` and `ml-dsa-87` as Active [13].
  - The reference is a C2SP document, `https://c2sp.org/httpsig-pq@v1.0.1`, not an IETF RFC [13].
  - Other entries: rsa-pss-sha512, rsa-v1_5-sha256, hmac-sha256, ecdsa-p256-sha256, ecdsa-p384-sha384 and ed25519 [13].
  - No hybrid (composite) httpsig algorithm appears in the registry [13].
  - An individual draft, "draft-skokan-httpbis-message-signatures-ml-dsa", was seen only in a search snippet. Its datatracker page returned 404, so it is UNVERIFIED [14].

### OAuth binding of HTTP Message Signatures

- The name `draft-ietf-oauth-http-message-signatures` was **not found**. The actual document is **draft-richer-oauth-httpsig-03**, *OAuth Proof of Possession Tokens with HTTP Message Signatures* [15]:
  - Dated 28 July 2026. Individual submission, not adopted by a WG, no intended status. Expires 29 January 2027.
  - Resource requests must cover `@method`, `@target-uri` and `authorization`.
  - The client SHOULD sign a digest when a body is present. The resource server MUST validate it if present.
  - Token requests MUST cover `content-digest` [15].
- An older WG draft, `draft-ietf-oauth-signed-http-request` ("A Method for Signing HTTP Requests for OAuth"), expired. It is history only (search snippet) [16].

### GNAP (RFC 9635), the closest standardized design to QAuth's per-request PoP

- **Status:** RFC 9635, *Grant Negotiation and Authorization Protocol (GNAP)*, October 2024, Standards Track [17].
- **Proofing methods** include `httpsig`, mutual TLS, detached JWS and attached JWS (Section 7.3) [17].
- **`httpsig` method, required coverage** (Section 7.3.1) [17]:
  - `@method` and `@target-uri` ("The full request URI").
  - `content-digest`, which is REQUIRED when the request has content.
  - `authorization` when the request is bound to an access token, which binds the token to the request.
- **Required parameters** [17]:
  - The `tag` parameter must be `gnap`.
  - `created` is required and must be checked against clock skew.
  - `nonce` is SHOULD. When it is present, "the verifier MUST determine that the nonce value is unique within a reasonably short time period."
  - The string form fixes the content digest to sha-256.
- **Comparison with QAuth v3:**
  - Covered: method, full URI, body digest, token (via the Authorization header), timestamp and nonce. QAuth v3 covers the same set.
  - Differences: QAuth makes the nonce mandatory, signs a hash of the token instead of the header, and uses a hybrid signature. GNAP does neither of the last two [17].

### WIMSE (workload-to-workload), an active httpsig profile

- **draft-ietf-wimse-http-signature-09**, dated 20 November 2026 [18]:
  - Submitted to the IESG for publication, in AD Evaluation, intended Proposed Standard.
  - Covers `@method`, `@path` and `@query`. `@authority` is deliberately excluded because proxies rewrite it.
  - Also covers `Content-Digest`, `Authorization`, `Txn-Token` and `Workload-Identity-Token` when present. Content-Digest is required with a body.
- **Nonce rules** [18]:
  - Nonces need at least 64 bits of entropy; 96 or more is recommended.
  - Recipients "MAY" keep a replay cache and "SHOULD" reject repeats.
  - The draft does **not** require replay caches to be shared across validators, so replay to another cluster member can succeed. Replay protection is not stated as a security goal.
- **Successor draft:** draft-ietf-wimse-wpt ("WIMSE Workload Proof Token", DPoP-inspired) replaces draft-ietf-wimse-s2s-protocol (search snippet; last update 2026-03-02) [19].

## 5. ML-DSA in JOSE/COSE, composites, NIST FIPS

### The "RFC 9964" claim is verified

- **RFC 9964**, *ML-DSA for JSON Object Signing and Encryption (JOSE) and CBOR Object Signing and Encryption (COSE)*, M. Prorock and O. Steele [21][22]:
  - Published May 2026, Proposed Standard (Standards Track).
  - Previously draft-ietf-cose-dilithium; -11 is the last version linked.
- **Registrations** [22]:

  | Name | JOSE `alg` | COSE value |
  |---|---|---|
  | ML-DSA-44 | `ML-DSA-44` | -48 |
  | ML-DSA-65 | `ML-DSA-65` | -49 |
  | ML-DSA-87 | `ML-DSA-87` | -50 |

  - New key type `AKP` (Algorithm Key Pair), COSE kty 7, with `pub` and `priv` parameters. For ML-DSA, `priv` is the 32-byte seed [22].
  - JOSE implementation requirement: Optional. COSE: Recommended = Yes [22].
- **Takeaway:** a pure ML-DSA-65 JWS is now standardized. A hybrid Ed25519 + ML-DSA-65 JWS is **not** (see below).

### Composite (hybrid) signatures

- **RFC 10073**, *Composite Module-Lattice-Based Digital Signature Algorithm (ML-DSA) for Use in X.509 Public Key Infrastructure* [23][24]:
  - November 2026, Standards Track (formerly draft-ietf-lamps-pq-composite-sigs; last draft -19).
  - Defines `id-MLDSA65-Ed25519-SHA512` (OID 1.3.6.1.5.5.7.6.48) [23].
  - Size table [24]:

    | Algorithm | Public key (bytes) | Signature (bytes) |
    |---|---|---|
    | ML-DSA-65 | 1,952 | 3,309 |
    | id-MLDSA65-Ed25519-SHA512 | 1,984 | 3,373 |

  - **Security notes** [23][24]:
    - EUF-CMA holds "if at least one of its component algorithms is EUF-CMA secure."
    - Composite ML-DSA does **not** offer SUF-CMA. "Applications where SUF-CMA security is critical SHOULD NOT use Composite ML-DSA."
    - It offers Weak Non-Separability for both components and a limited form of Strong Non-Separability for the ML-DSA component.
- **draft-ietf-jose-pq-composite-sigs-07**, *PQ/T Hybrid Composite Signatures for JOSE and COSE* [25a]:
  - 23 November 2026. JOSE WG document, IESG state "I-D Exists", Standards Track on the cover.
  - Authors: Prabel, Sun (Huawei), Gray (Entrust), Reddy.K (Nokia).
  - JOSE algorithms: `ML-DSA-44-ES256`, `ML-DSA-65-ES256`, `ML-DSA-65-ES384`, `ML-DSA-87-ES384`, `ML-DSA-44-Ed25519`.
  - **There is no ML-DSA-65 + Ed25519 JOSE identifier in -07** [25a]. QAuth v3's exact pairing therefore has an X.509 composite OID but no JOSE/COSE codepoint.
  - The construction delegates to RFC 10073. It uses the prefix "CompositeAlgorithmSignatures2025", a per-algorithm label, a pre-hash, and requires both components to verify [25a].
- **RFC 9955**, *Hybrid Signature Spectrums* (Bindel, Hale, Connolly, Driscoll) [26][27]:
  - July 2026, Informational (formerly draft-ietf-pquip-hybrid-signature-spectrums-07).
  - Defines Weak Non-Separability (WNS), Strong Non-Separability (SNS) and Simultaneous Verification (SV).
  - Plain concatenation without artifacts is the weakest point on the spectrum: stripping can go undetected.
  - WNS does not stop component forgeries; SNS or no key reuse is needed [26].
  - **Relevance:** in an AND-composition, if the Ed25519 or ML-DSA key is also used standalone elsewhere, a stripped component may verify on its own. Domain-separation labels and key non-reuse matter [26].

### NIST FIPS

- **FIPS 204** (ML-DSA): published and effective August 13, 2024 [20].
  - Table 2, sizes in bytes [20]:

    | Parameter set | Private key | Public key | Signature |
    |---|---|---|---|
    | ML-DSA-44 | 2,560 | 1,312 | 2,420 |
    | ML-DSA-65 | 4,032 | 1,952 | 3,309 |
    | ML-DSA-87 | 4,896 | 2,592 | 4,627 |

- **FIPS 203** (ML-KEM) and **FIPS 205** (SLH-DSA): released August 2024 alongside FIPS 204 [28].
- **FIPS 206 (FN-DSA/Falcon): not finalized.**
  - NIST's PQC project page says only that Falcon was "selected for ongoing standardization; that process is underway" [28].
  - Secondary trackers disagree on whether an initial public draft exists as of December 2026 (search snippets) [29]. Treat it as **no final FIPS 206; draft status UNVERIFIED**.
- **HQC:** selected for standardization (2025 news item), process underway [28].
- **Derived:** an Ed25519 + ML-DSA-65 signature is 64 + 3,309 = 3,373 bytes, which matches RFC 10073 [24]. That is about 4,498 base64url characters, consistent with QAuth's ≈4.5 KB proof. Two such signatures plus the encrypted claims are consistent with the ≈5.2 KB token.

## 6. Hybrid / post-quantum TLS

- **RFC 10024**, *Post-Quantum Traditional (PQ/T) Hybrid Key Agreement Mechanisms for TLS 1.3* [30]:
  - August 2026, Proposed Standard (formerly draft-ietf-tls-ecdhe-mlkem-05).
  - Groups: **X25519MLKEM768 = 4588 (0x11EC)**, Recommended Y; SecP256r1MLKEM768 = 4587; SecP384r1MLKEM1024 = 4589 [30].
- **draft-ietf-tls-mldsa-06**, *Use of ML-DSA in TLS 1.3* [25]:
  - Dated 11 September 2026. IESG state **RFC Ed Queue**, intended Informational. Not yet an RFC.
  - Codepoints: mldsa44 0x0904, mldsa65 0x0905, mldsa87 0x0906 [25].
- **OpenSSL 3.5.0** [31]:
  - Released April 8, 2025 (LTS, supported to April 8, 2030).
  - Adds ML-KEM, ML-DSA and SLH-DSA.
  - Default TLS keyshares offer X25519MLKEM768 and X25519 (search snippet from the release notes and announcements).
  - One mailing-list snippet says 3.5's ML-DSA is one-shot only, with streaming (init/update/final) in 3.6 (UNVERIFIED) [31].
- **Microsoft** [32]:
  - PQC TLS Pilot Program launched August 27, 2026, with ML-DSA-87 roots from seven CAs.
  - Pilot certificates are "not publicly trusted" and must not be used in production.
  - ML-DSA certificates are testable on Windows 11 from the July 28, 2026 updates.

## 7. Post-quantum authentication research

- **Schardong, Giron, Müller, Custódio**, "Post-Quantum Electronic Identity: Adapting OpenID Connect and OAuth 2.0 to the Post-Quantum Era", *Cryptology and Network Security* (LNCS), pp. 371–390, Springer, 2022 [33].
  - The title "Post-Quantum OpenID Connect" is **not** the published title; the authors are confirmed [33].
  - A 2026 survey describes it as the first full-stack empirical evaluation of PQ OAuth/OIDC, replacing TLS key exchange and JWT signatures with Kyber and NIST-finalist signatures (search snippet; full text not opened) [34].
- **Mallick, Kundu, Kompella**, "Study of Post Quantum status of Widely Used Protocols", arXiv:2603.28728, 30 March 2026 [34].
  - Covers nine protocols including OIDC.
  - Finds that "key exchange proves consistently easier to migrate than authentication" [34].
- **KEMTLS:** Schwabe, Stebila, Wiggers, "Post-quantum TLS without handshake signatures", ACM CCS 2020, IACR ePrint 2020/534 [35]:
  - Replaces handshake signatures with KEM-based authentication.
  - A size-optimized KEMTLS needs less than half the bandwidth of size-optimized PQ TLS 1.3.
  - It cuts server CPU cycles by almost 90% in the speed-optimized setting (search snippet).
  - IETF continuation: draft-celi-wiggers-tls-authkem, an individual draft, with an October 2026 version -08 seen in a search snippet [35].
- **Bindel, Herath, McKague, Stebila**, "Transitioning to a Quantum-Resistant Public Key Infrastructure", PQCrypto 2017, IACR ePrint 2017/460 [36].
  - Covers signature combiners and separability. Tests in libraries found some software struggles with larger certificates (search snippet of the abstract).
- **Bindel and Hale**, "A Note on Hybrid Signature Schemes", 23 March 2023 (SandboxAQ listing; search snippet) [37].
  - Tailored Fiat-Shamir (Dilithium/Falcon) + RSA/DSA combinations, with weak and strong separability goals; formal analysis deferred.
  - The ePrint number is UNVERIFIED.
- **Cloudflare, "Sizing up post-quantum signatures"**, B. Westerbaan, 8 November 2021 [38]:
  - With a 30-packet initcwnd, +35 kB gave a 40% slower median handshake.
  - Dilithium2 (about 17 kB extra) gave about 20% median slowdown. With a standard initcwnd of 10, the authors expect 60–80%.
  - Bumps at 10 kB and 30 kB suggest clients or middleboxes that cannot handle those sizes.
  - OpenSSL rejected a 102 kB chain; Go's TLS client rejected handshakes over 64 kB.
- **Cloudflare, "A look at the latest post-quantum signature standardization candidates"** (URL slug another-look-at-pq-signatures), Westerbaan and Valenta, 7 November 2024 [39]:
  - Drop-in ML-DSA adds 14.7 kB to a TLS handshake.
  - Earlier experiments saw a steep rise in failures above 10 kB added.
  - Chrome targets no more than 10% handshake regression.
  - ML-DSA-65 public key plus signature is 5.2 kB.
- **PQ JWT performance (IEEE)**, "Post-Quantum Security: A Performance Comparison of Classical and Quantum-Resistant JWT Signature Algorithms in a Spring Boot Monolithic Architecture" [40]:
  - IEEE page blocked (HTTP 418). Title and findings from a search snippet only: ML-DSA-44 and Falcon-512 performed strongly, and microbenchmark rankings did not carry over to HTTP throughput. Venue, year and authors are UNVERIFIED.
- **Industry papers with ML-DSA-signed OAuth tokens:**
  - **QORE** (arXiv:2510.19982, 22 Oct 2025): "PQ-OAuth" issues JWTs signed with ML-DSA in a 5G core [41].
  - **Q-RAN** (arXiv:2510.19968, 22 Oct 2025): composite Ed448-ML-DSA-65 signatures. It claims the composite "guarantees SUF-CMA", which **contradicts** RFC 10073 §9.2.2 [42][24].
  - Neither paper defines a proof-of-possession binding to the HTTP request [41][42].
- **Keycloak / cookie limits:** a third-party vendor blog estimates an ML-DSA-65-signed token at about 5,145 characters versus about 1,075 for RS256 (search snippet) [43].
  - RFC 6265 only requires browsers to support "At least 4096 bytes per cookie" [44].

## 8. Commercial products and announcements (verified only)

- **AWS KMS** [45][46]:
  - ML-DSA announced June 13, 2025. Key specs `ML_DSA_44`, `ML_DSA_65`, `ML_DSA_87`.
  - Keys are held in FIPS 140-3 Level 3 HSMs.
  - `RAW` messages up to 4 KB; larger messages need `EXTERNAL_MU`, the 64-byte μ from FIPS 204 §6.2.
  - No hybrid/composite signing is mentioned.
- **Google Cloud KMS** [47]:
  - General availability of PQ signatures (ML-DSA-44/65/87, SLH-DSA-SHA2-128s) announced July 29, 2026 (blog by Matt Etemad).
  - Preview was February 2025 (search snippet).
- **Descope** [48]:
  - Opt-in **ML-DSA-44** session and refresh tokens per RFC 9964. Because of their size (about 2.4 KB signatures), the session token is returned in the response body instead of a cookie.
  - OIDC/OAuth and SAML tokens stay classical "because those standards don't yet define post-quantum signatures."
  - No hybrid signature. The page is dated 6 Dec 2026 in its metadata.
- **Authelia:** ML-DSA-44/65/87 JOSE signatures for OIDC/OAuth since v4.39.21 (3 Sep 2026). No hybrid mentioned [49].
- **authentik 2026.11:**
  - OAuth2/OIDC providers can sign ID tokens, access tokens and client assertions with ML-DSA.
  - The proxy outpost can verify them.
  - WebAuthn accepts ML-DSA credentials, but no authenticator supports them yet (search snippet; page not opened) [50].
- **Keycloak:** no released ML-DSA token signing found. A third-party blog cites a PQC readiness epic (#43690) on the 27.0 milestone and FAPI executors that reject ML-DSA (search snippet; issues not opened, UNVERIFIED) [43].
- **Okta / Auth0 / Microsoft Entra:** no announcement of ML-DSA-signed tokens found [51][52].
  - Microsoft's Quantum Safe Program lists identity and authentication among domains being prepared (search snippet) [52].
  - An Auth0 community thread mentions JWT.io tooling support for ML-DSA, which is tooling, not product (search snippet) [51].
- **QuSecure, PQShield, SandboxAQ, Cloudflare Access:** no verifiable PQ-signed auth-token product found in this survey [50].
  - Unverified vendor claims (authID biometric platform with ML-DSA-65, Cryptsoft hybrid-PQC token PoC, Yubico PQC beta) appear only in search snippets: UNVERIFIED [50].
- **No vendor found that ships hybrid (AND-composed) classical + PQ access tokens with per-request hybrid PoP.** This is "not found", not "does not exist".

## 9. Replay prevention, token references, header limits

### Token references and compaction

- **RFC 7662**, *OAuth 2.0 Token Introspection*, October 2015, Standards Track [53].
- **RFC 8693** (Token Exchange), January 2020, Standards Track [54].
- **Phantom token pattern (Curity):** opaque reference tokens outside the network. The gateway introspects (optionally `Accept: application/jwt`) and forwards a JWT internally, with the cache keyed on the opaque token [55].
  - This is a direct prior-art option for keeping a 5.2 KB PQ token off the public edge.
- **Replay stores:**
  - DPoP: jti store is optional, and shared state "may not always be feasible" [9].
  - GNAP: nonce uniqueness is MUST when a nonce is present [17].
  - WIMSE httpsig: replay cache is MAY, not required to be shared [18].
  - QAuth's mandatory, shared, atomic nonce consumption is stricter than all three.

### Proxy and server header limits (defaults)

| Component | Limit | Source |
|---|---|---|
| nginx `large_client_header_buffers` | default **4 × 8k**. A single header field larger than one buffer gives **400**; a request line larger gives **414**. Also applies to HTTP/2 and HTTP/3, where the buffer limits the HPACK/QPACK-*compressed* field size. | [56] |
| nginx `client_header_buffer_size` | default **1k** (larger headers move to the large buffers) | [56] |
| Apache httpd `LimitRequestFieldSize` | default **8190** bytes per header field | [57] |
| Apache `LimitRequestLine` / `LimitRequestFields` | default **8190** bytes / **100** fields | [57] |
| AWS ALB | request line **16 K**, single header **16 K**, entire request header **64 K**, entire response header **32 K**; not adjustable | [58] |
| AWS CloudFront | maximum request length including headers and query string (excluding body) **32,768 bytes**; URL **8,192 bytes** | [59] |
| Cloudflare | request headers total **128 KB**, raised 16 Oct 2025 from 32 KB total / 16 KB per header. No current per-header limit is stated. | [60][61] |
| Google Cloud ALB (global external, regional) | URL + all headers ≤ **60 KiB**, not adjustable (classic ALB: 64 KiB) | [62] |
| Envoy `max_request_headers_kb` | default **60 KiB**, maximum 96 KiB (search snippet of the API docs; not opened) | [63] |
| Node.js `http.maxHeaderSize` | default **16 KiB** (search snippet; not opened) | [63] |
| HTTP semantics | senders/recipients should support URIs and request lines of at least **8000 octets** | [64][65] |

- The CloudFront custom-header limits (1,783-character value, 10,240 total) apply to headers that CloudFront **adds** to origin requests or responses, not to viewer request headers [59].
- **Derived for QAuth v3:**
  - Authorization of about 5.2 KB plus a proof header of about 4.5 KB is about 9.7 KB of PoP headers per request.
  - Each header is under nginx's 8k and Apache's 8190 per-field defaults on its own. Any growth (claims, ML-DSA-87, or putting both in one header) would hit them.
  - The combined size fits ALB (64 K), CloudFront (32,768 total including all other headers and URL), GCP (60 KiB) and Cloudflare (128 KB).
  - Carrying a DPoP-style `jwk` with an ML-DSA-65 key would add about 2.6 KB per request.

### HPACK (RFC 7541) and HTTP/2

- **RFC 7541**, *HPACK: Header Compression for HTTP/2*, May 2015, Standards Track [66].
  - Literals may use "a static Huffman code" [66].
  - An entry's size is name length + value length + 32 [66].
  - "An attempt to add an entry larger than the maximum size causes the table to be emptied of all existing entries" [66].
- **RFC 9113:** the initial `SETTINGS_HEADER_TABLE_SIZE` is **4,096 octets**, and the initial `SETTINGS_MAX_HEADER_LIST_SIZE` is unlimited (advisory) [67].
- **Derived:**
  - A 5.2 KB token header exceeds the default 4,096-octet dynamic table, so under default settings it cannot be indexed. Re-sending it on a connection gets no HPACK reuse, and an encoder that tries to index it empties the table.
  - A fresh per-request proof is unique by design, so it never benefits from indexing.
  - Huffman coding still applies, but the base64url compression ratio is UNVERIFIED (not measured here).
- RFC 7541 §7.1 notes that high-entropy values resist CRIME-style recovery, while low-entropy values remain vulnerable [66].

## 10. Patent screen (non-exhaustive, not legal advice)

These are patents and applications actually opened on Google Patents, unless noted. None was found that claims hybrid classical + PQ signed access tokens with per-request PoP binding to method, URL, body hash and nonce. That reflects a few keyword searches only; a professional freedom-to-operate search would be needed.

| # | Number | Title | Assignee | Dates / status | Relevance |
|---|---|---|---|---|---|
| P1 | US20220006835A1 (granted US11374975B2) | TLS integration of post quantum cryptographic algorithms | IBM | filed 2020-07-02; granted 2022-06-28; Active | PQ added to the TLS handshake [68] |
| P2 | WO2022003009A1 / JP2023531241A | TLS integration of post quantum cryptographic algorithms (family of P1; search snippet only) | (IBM, UNVERIFIED) | — | Hybrid classical + PQ in parallel [69] |
| P3 | US11456877B2 | Unified accelerator for classical and post-quantum digital signature schemes in computing environments | Intel | filed 2019-06-28; granted 2022-09-27; Expired – fee related | Hardware for classical + XMSS [70] |
| P4 | WO2023080842A2 | Method and system for protecting digital signatures | Pqcee Pte Ltd | filed 2022-10-26; published 2023-05-11 | Quantum-secure proof added to classical signatures, backward compatible [71] |
| P5 | US12200122B1 | Systems and methods for advanced quantum-safe PKI credentials for authentications | Cable Television Laboratories | filed 2021-08-06; granted 2025-01-14; Active | Post-authentication symmetric seed layer over PKI auth [72] |
| P6 | US20250071112A1 (granted US12463969B2) | System and method of quantum-resistant passwordless authentication | King Fahd University of Petroleum and Minerals | filed 2023-08-23; granted 2025-11-04 | Lattice fuzzy commitment over biometrics; no access tokens [73] |
| P7 | US20260121857A1 | Methods and systems for quantum-authenticated digital token generation | Individual (M. A. Abdelsamie) | filed 2025-06-17; published 2026-04-30; Pending | Ledger tokens; ECDSA *or* Dilithium/Falcon, not hybrid; no PoP or HTTP binding in the portion read [74] |
| P8 | CN115345618B | Blockchain transaction verification with hybrid post-quantum digital signatures (search snippet only) | UNVERIFIED | — | Hybrid PQ signature in certificate extension [69] |

## Note: a namesake project found during search

- A search result showed a GitHub issue in a repository **qauth-labs/qauth** titled "feat(resource-guard): check the post-quantum half without introspection credentials" [75].
- The snippet describes a "PQC-Signature" request field signing the access token in the Authorization header (Bearer and DPoP).
- I did not open it, per the instruction not to research QAuth itself. The caller should check whether this is the same project or a namesake, since the name and design overlap.

---

## Observed gaps (what the literature leaves open)

1. **No standard for hybrid PoP in OAuth.**
   - DPoP is single-algorithm JWS and omits the body [9].
   - The OAuth httpsig profile is an unadopted individual draft [15].
   - GNAP and WIMSE define httpsig binding but no hybrid algorithm [17][18].
   - The IANA httpsig registry has only pure `ml-dsa-*` entries, from a C2SP spec, and no composite [13].
2. **No JOSE identifier for ML-DSA-65 + Ed25519.**
   - draft-ietf-jose-pq-composite-sigs-07 lists only ML-DSA-44-Ed25519 among EdDSA pairings and is still a WG draft [25a].
   - RFC 10073 has the OID but is X.509-only [23].
3. **OIDC/OAuth ecosystems have not adopted PQ signatures.**
   - OpenID Foundation's 2024 panel said the area "requires immediate attention" but set no concrete plan [76].
   - Descope keeps OIDC/SAML classical until standards exist [48].
   - Keycloak's FAPI path reportedly rejects ML-DSA (UNVERIFIED) [43].
4. **Size in HTTP headers and cookies.**
   - ML-DSA-65 alone is 3,309 bytes per signature [20].
   - Cookies are only guaranteed 4,096 bytes [44], and Descope moved PQ session tokens out of cookies [48].
   - Default per-field limits of 8k (nginx) and 8190 (Apache) leave little headroom [56][57].
   - HPACK's default 4,096-octet table cannot index a 5 KB token [66][67].
5. **Size on the wire more generally.** Cloudflare measured slowdowns and middlebox failures as PQ signature bytes grow, and calls ML-DSA a costly drop-in [38][39]. The same bandwidth pressure applies to every API request carrying about 9.7 KB of PoP headers (Derived).
6. **Cost of verifying PoP on every request.** No peer-reviewed measurement of hybrid ML-DSA PoP on every API request was found. The only JWT performance study seen was in snippet form [40]; dedicated DPoP-with-ML-DSA benchmarks were not found (search snippet) [40].
7. **Replay at scale is optional in the standards.**
   - DPoP admits shared jti state "may not always be feasible" [9].
   - WIMSE does not require shared replay caches [18].
   - No standard specifies a shared, atomic nonce-plus-revocation store.
8. **Hybrid security notions are unsettled in practice.**
   - Composite ML-DSA lacks SUF-CMA [24], yet at least one deployment paper claims SUF-CMA for an Ed448-ML-DSA-65 composite [42].
   - RFC 9955 warns that concatenation without artifacts allows stripping, and that WNS does not stop component forgery without SNS or no key reuse [26].
9. **Authentication migration lags key exchange.**
   - The 2026 protocol survey finds authentication harder to migrate than key exchange [34].
   - ML-DSA in TLS is still in the RFC Editor queue [25], and Microsoft's PQ certificates are pilot-only [32].
10. **FN-DSA (smaller signatures) is not available.** FIPS 206 is not final [28][29], so ML-DSA remains the only FIPS lattice signature option today.

---

## References (all accessed 2026-12-14)

1. RFC 6749, The OAuth 2.0 Authorization Framework. https://www.rfc-editor.org/rfc/rfc6749.txt
2. RFC 6750, OAuth 2.0 Bearer Token Usage. https://www.rfc-editor.org/rfc/rfc6750.txt
3. RFC 7636, Proof Key for Code Exchange. https://www.rfc-editor.org/rfc/rfc7636.txt
4. OpenID Connect Core 1.0 incorporating errata set 2. https://openid.net/specs/openid-connect-core-1_0.html
5. RFC 9700, Best Current Practice for OAuth 2.0 Security. https://www.rfc-editor.org/info/rfc9700
6. RFC 9207, OAuth 2.0 Authorization Server Issuer Identification. https://www.rfc-editor.org/rfc/rfc9207.txt
7. RFC 7519, JSON Web Token. https://www.rfc-editor.org/rfc/rfc7519.txt
8. RFC 7515, JSON Web Signature. https://www.rfc-editor.org/rfc/rfc7515.txt
9. RFC 9449, OAuth 2.0 Demonstrating Proof of Possession (DPoP). https://www.rfc-editor.org/rfc/rfc9449.html (and .txt)
10. RFC 8705, OAuth 2.0 Mutual-TLS Client Authentication and Certificate-Bound Access Tokens. https://www.rfc-editor.org/rfc/rfc8705.txt
11. RFC 9421, HTTP Message Signatures. https://www.rfc-editor.org/rfc/rfc9421.txt
12. RFC 9530, Digest Fields. https://www.rfc-editor.org/rfc/rfc9530.txt
13. IANA, HTTP Message Signature registries. https://www.iana.org/assignments/http-message-signature/http-message-signature.xhtml
14. Search snippet: draft-skokan-httpbis-message-signatures-ml-dsa (GitHub mirror listing). https://awesome.ecosyste.ms/projects/github.com%2Fpanva%2Fdraft-httpbis-message-signatures-ml-dsa ; datatracker 404: https://datatracker.ietf.org/doc/draft-skokan-httpbis-message-signatures-ml-dsa/
15. draft-richer-oauth-httpsig-03, OAuth Proof of Possession Tokens with HTTP Message Signatures. https://datatracker.ietf.org/doc/draft-richer-oauth-httpsig/
16. draft-ietf-oauth-signed-http-request-03 (search snippet). https://datatracker.ietf.org/doc/html/draft-ietf-oauth-signed-http-request-03
17. RFC 9635, Grant Negotiation and Authorization Protocol (GNAP). https://www.rfc-editor.org/rfc/rfc9635.txt
18. draft-ietf-wimse-http-signature-09, WIMSE Workload-to-Workload Authentication with HTTP Signatures. https://datatracker.ietf.org/doc/draft-ietf-wimse-http-signature/
19. draft-ietf-wimse-wpt (search snippet). https://datatracker.ietf.org/doc/draft-ietf-wimse-wpt/
20. NIST FIPS 204, Module-Lattice-Based Digital Signature Standard (Table 2). https://nvlpubs.nist.gov/nistpubs/FIPS/NIST.FIPS.204.pdf
21. RFC 9964 info page. https://www.rfc-editor.org/info/rfc9964
22. draft-ietf-cose-dilithium / RFC 9964 datatracker. https://datatracker.ietf.org/doc/draft-ietf-cose-dilithium/
23. draft-ietf-lamps-pq-composite-sigs / RFC 10073 datatracker. https://datatracker.ietf.org/doc/draft-ietf-lamps-pq-composite-sigs/
24. RFC 10073, Composite ML-DSA for Use in X.509 PKI. https://www.rfc-editor.org/rfc/rfc10073.txt
25. draft-ietf-tls-mldsa-06, Use of ML-DSA in TLS 1.3. https://datatracker.ietf.org/doc/draft-ietf-tls-mldsa/
25a. draft-ietf-jose-pq-composite-sigs-07, PQ/T Hybrid Composite Signatures for JOSE and COSE. https://datatracker.ietf.org/doc/draft-ietf-jose-pq-composite-sigs/
26. RFC 9955 / draft-ietf-pquip-hybrid-signature-spectrums datatracker. https://datatracker.ietf.org/doc/draft-ietf-pquip-hybrid-signature-spectrums/
27. RFC 9955 text. https://www.rfc-editor.org/rfc/rfc9955.txt
28. NIST CSRC, Post-Quantum Cryptography project. https://csrc.nist.gov/projects/post-quantum-cryptography
29. Search snippets on FIPS 206 status, e.g. https://quantumsecuritydefence.com/insights/fips-206-fn-dsa/ and https://brandefense.io/pqc/standards/fips-206-fn-dsa/
30. RFC 10024 / draft-ietf-tls-ecdhe-mlkem datatracker. https://datatracker.ietf.org/doc/draft-ietf-tls-ecdhe-mlkem/ (text: https://www.rfc-editor.org/rfc/rfc10024.txt)
31. OpenSSL 3.5 release notes and announcements (search snippets). https://openssl-library.org/news/openssl-3.5-notes ; https://openssl-library.org/post/2025-04-08-openssl-35-final-release ; https://groups.google.com/a/openssl.org/g/openssl-users/c/QciW69iEOCg
32. Microsoft Security Blog, "Post-quantum authentication: why organizations should start testing certificate ecosystems now" (8 Oct 2026). https://microsoft.com/en-us/security/blog/2026/10/08/post-quantum-authentication-why-organizations-should-start-testing-certificate-ecosystems-now
33. Crossref metadata, Schardong et al., doi:10.1007/978-3-031-20974-1_20. https://api.crossref.org/works/10.1007/978-3-031-20974-1_20
34. Mallick, Kundu, Kompella, Study of Post Quantum status of Widely Used Protocols, arXiv:2603.28728. https://arxiv.org/abs/2603.28728
35. Schwabe, Stebila, Wiggers, KEMTLS, IACR ePrint 2020/534 (search snippet). https://eprint.iacr.org/2020/534/ ; AuthKEM draft: https://www.ietf.org/ietf-ftp/internet-drafts/draft-celi-wiggers-tls-authkem-08.html
36. Bindel et al., Transitioning to a Quantum-Resistant PKI, ePrint 2017/460 (search snippet). https://eprint.iacr.org/2017/460
37. Bindel and Hale, A Note on Hybrid Signature Schemes (search snippet). https://pub.sandboxaq.com/publications/a-note-on-hybrid-signature-schemes
38. Cloudflare, Sizing up post-quantum signatures (8 Nov 2021). https://blog.cloudflare.com/sizing-up-post-quantum-signatures/
39. Cloudflare, A look at the latest post-quantum signature standardization candidates (7 Nov 2024). https://blog.cloudflare.com/another-look-at-pq-signatures/
40. IEEE Xplore 11745105, PQ JWT performance comparison (search snippet; page blocked). https://ieeexplore.ieee.org/abstract/document/11745105/
41. Rathi et al., QORE: Quantum Secure 5G/B5G Core, arXiv:2510.19982. https://arxiv.org/pdf/2510.19982
42. Rathi et al., Q-RAN: Quantum-Resilient O-RAN Architecture, arXiv:2510.19968. https://arxiv.org/pdf/2510.19968
43. Skycloak blog on PQ OIDC, ML-DSA and cookie limits in Keycloak (search snippet). https://skycloak.io/blog/post-quantum-oidc-ml-dsa-cookie-limits-keycloak/
44. RFC 6265, HTTP State Management Mechanism, §6.1. https://www.rfc-editor.org/rfc/rfc6265.txt
45. AWS What's New, AWS KMS adds support for post-quantum ML-DSA digital signatures (13 Jun 2025). https://aws.amazon.com/about-aws/whats-new/2025/06/aws-kms-post-quantum-ml-dsa-digital-signatures
46. AWS KMS Developer Guide, Post-quantum keys in AWS KMS. https://docs.aws.amazon.com/kms/latest/developerguide/mldsa.html
47. Google Cloud Blog, quantum-safe digital signatures in Cloud KMS GA (29 Jul 2026). https://cloud.google.com/blog/products/identity-security/future-proofing-data-integrity-quantum-safe-digital-signatures-in-cloud-kms
48. Descope blog, post-quantum cryptography. https://www.descope.com/blog/post/descope-post-quantum-cryptography
49. Authelia, Post-Quantum Cryptography. https://www.authelia.com/overview/security/post-quantum-cryptography/
50. Search snippets: authentik 2026.11 (https://goauthentik.io/blog/2026-11-03-how-authentik-is-handling-post-quantum-cryptography/), authID (https://www.stocktitan.net/news/AUID/auth-id-launches-industry-first-quantum-resistant-biometric-fc6xouh4hkhs.html), Cryptsoft (https://sg.finance.yahoo.com/news/cryptsoft-demonstrates-hybrid-pqc-authentication-230100630.html)
51. Auth0 community thread on ML-DSA in jwt.io (search snippet). https://community.auth0.com/t/will-jwt-io-support-the-newly-standardized-ml-dsa-algorithms/201685
52. Microsoft Tech Community, PQC APIs GA on Windows (search snippet). https://techcommunity.microsoft.com/t5/microsoft-security-community/post-quantum-cryptography-apis-now-generally-available-on/ba-p/4469093
53. RFC 7662, OAuth 2.0 Token Introspection. https://www.rfc-editor.org/rfc/rfc7662.txt
54. RFC 8693, OAuth 2.0 Token Exchange. https://www.rfc-editor.org/rfc/rfc8693.txt
55. Curity, Phantom Token Pattern / introspection (search snippets). https://curity.io/resources/learn/phantom-token-pattern ; https://curity.io/resources/learn/introspect-with-phantom-token/
56. nginx ngx_http_core_module docs. https://nginx.org/en/docs/http/ngx_http_core_module.html
57. Apache httpd 2.4 core docs. https://httpd.apache.org/docs/2.4/mod/core.html
58. AWS ELB, Quotas for your Application Load Balancers. https://docs.aws.amazon.com/elasticloadbalancing/latest/application/load-balancer-limits.html
59. Amazon CloudFront Developer Guide, Quotas. https://docs.aws.amazon.com/AmazonCloudFront/latest/DeveloperGuide/cloudfront-limits.html
60. Cloudflare, Connection limits. https://developers.cloudflare.com/fundamentals/reference/connection-limits/
61. Cloudflare changelog, header limit increase (16 Oct 2025). https://developers.cloudflare.com/changelog/2025-10-16-header-limit-increase/
62. Google Cloud Load Balancing, Quotas and limits. https://docs.cloud.google.com/load-balancing/docs/quotas
63. Search snippets: Envoy max_request_headers_kb and Node.js maxHeaderSize, e.g. https://docs.tetrate.io/service-bridge/troubleshooting/Maximum-header-size-exceed ; https://beta.docs.nodejs.org/http/maxHeaderSize
64. RFC 9110, HTTP Semantics (URI length ≥ 8000 octets). https://www.rfc-editor.org/rfc/rfc9110.txt
65. RFC 9112, HTTP/1.1 (request-line ≥ 8000 octets). https://www.rfc-editor.org/rfc/rfc9112.txt
66. RFC 7541, HPACK: Header Compression for HTTP/2. https://www.rfc-editor.org/rfc/rfc7541.txt
67. RFC 9113, HTTP/2 (SETTINGS initial values). https://www.rfc-editor.org/rfc/rfc9113.txt
68. Google Patents US20220006835A1. https://patents.google.com/patent/US20220006835A1/en
69. Search snippets, Google Patents WO2022003009A1 / JP2023531241A / CN115345618B. https://patents.google.com/patent/WO2022003009A1/en ; https://patents.google.com/patent/CN115345618B/zh
70. Google Patents US11456877B2. https://patents.google.com/patent/US11456877B2/en
71. Google Patents WO2023080842A2. https://patents.google.com/patent/WO2023080842A2/en
72. Google Patents US12200122B1. https://patents.google.com/patent/US12200122B1/en
73. Google Patents US20250071112A1. https://patents.google.com/patent/US20250071112A1/en
74. Google Patents US20260121857A1. https://patents.google.com/patent/US20260121857A1/en
75. Search snippet: GitHub qauth-labs/qauth issue #1234 (not opened). https://github.com/qauth-labs/qauth/issues/1234
76. OpenID Foundation, Post-Quantum Identity Standards (7 May 2024). https://www.openid.net/post-quantum-identity-standards/
