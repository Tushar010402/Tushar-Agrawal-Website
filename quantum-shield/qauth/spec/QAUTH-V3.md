# QAuth v3: canonical protocol specification (experimental)

**Profile identifier:** `qauth-v3-experimental` · **Wire version:** `0x03` · **Status:** experimental, not independently reviewed, not for production
**Derived from:** the Rust reference implementation on branch `qauth/security-hardening-20261213`. Where this document and that code disagree, the disagreement is a defect to be resolved, never silently accepted.

This document supersedes, for v3, the historical `QAUTH-CORE.md`, `QTOKEN-FORMAT.md` and `QAUTH-POLICY.md` (v1). It also supersedes the wire-format statements in the `EXPERIMENTAL-*.md` increment notes; those notes stay as design history and component detail. The key words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## 1. Versioning and fallback

- The only accepted wire version is `0x03`. It is incompatible with v1 and v2 tokens, keys and proofs.
- Implementations MUST reject any other version byte. They MUST NOT fall back to an earlier version, to classical-only signatures, or to an unsigned or unencrypted mode. A deployment moving to v3 reissues credentials.
- **Policy language:** [QAUTH-POLICY.md](QAUTH-POLICY.md), as restricted by [EXPERIMENTAL-POLICY-HARDENING.md](EXPERIMENTAL-POLICY-HARDENING.md).
- The legacy Go, Python, TypeScript and WASM APIs (v1) are not v3 implementations. Only the native engine (`qauth-client-v3`) and its wrappers (`qauth.v3`, Go `qauth/v3`, TypeScript `v3.ts`) speak v3.

## 2. Primitives

| Use | Primitive | Notes |
|---|---|---|
| Classical signature | Ed25519 (RFC 8032) | `verify_strict` (rejects non-canonical and small-order encodings) |
| Post-quantum signature | ML-DSA-65 (FIPS 204), pure, **empty context** | Provider `pqcrypto-mldsa =0.1.2` (PQClean). Signing is the provider's default (randomized) |
| Claims encryption | XChaCha20-Poly1305 | 32-byte key, 24-byte random nonce, 16-byte tag |
| Hash | SHA-256 | |
| Claims encoding | CBOR (RFC 8949) via `ciborium` | Inside the AEAD; see §11 |
| Text encoding | base64url without padding (RFC 4648 §5) | Decoders reject padding and non-zero trailing bits; several fields also re-encode and compare |

**Dual signature.** `ed25519_sig (64) ‖ mldsa65_sig (3309)` = 3373 bytes. A dual signature is valid only if **both** components verify over the same message (AND, never OR). Wrong lengths are rejected before verification.

**Hybrid key ID.** `key_id = SHA-256("QAuth/Ed25519-ML-DSA-65/key-id/v3\0" ‖ ed25519_pk (32) ‖ mldsa65_pk (1952))`. The same derivation is used for issuer keys, identity-adapter keys and client keys. In text it is written as 64 lowercase hex characters.

Strings shown as `"…\0"` are ASCII and include the trailing NUL byte. All integers are big-endian. `len32(x)` means `u32_be(byte_length(x)) ‖ x`.

## 3. QToken v3 envelope

```
offset  size   field
0       1      version            = 0x03
1       1      token_type         0x01 access (0x02 refresh, 0x03 identity, 0x04 device are reserved)
2       32     issuer key_id
34      8      created_at_ms      u64, authenticated, not validated (§11)
42      2      enc_len            u16 = 24 + ciphertext_len + 16, enc_len >= 40
44      24     nonce
68      n      ciphertext         CBOR claims (§4)
68+n    16     tag
...     3373   dual signature
...     96     binding: device_key_hash (32) ‖ client_key_hash (32) ‖ ip_hash (32)
```

- **Length.** The total length MUST equal `42 + 2 + enc_len + 3373 + 96` exactly. Trailing or missing bytes are rejected.
- **Encoding.** The token is base64url-encoded. The encoded length is at most `ceil((42 + 2 + 65535 + 3373 + 96) × 4 / 3)`.
- **AEAD associated data:** `"QAuth/QToken/v3/aad\0" ‖ header (42) ‖ binding (96)`.
- **Signature message:** `"QAuth/QToken/v3/signature\0" ‖ header (42) ‖ u16(enc_len) ‖ nonce ‖ ciphertext ‖ tag ‖ binding (96)`.
- **Binding.** For access tokens issued by v3:
  - `client_key_hash = SHA-256(client key_id)`;
  - `device_key_hash` and `ip_hash` are all-zero (unused).

  A non-zero device or IP hash requires the corresponding trusted value at the gate.

**Validation order** (the resource gate):
1. decode;
2. check the version;
3. check that the type is access;
4. verify the dual signature against the configured issuer key, whose key_id MUST equal header `key_id`;
5. decrypt;
6. check the time claims with a configured skew (0–300 s; default 60);
7. check the required claims;
8. require an exact `iss`;
9. require that `aud` contains the configured audience.

## 4. Access-token claims (CBOR map)

| Key | Type | Rule |
|---|---|---|
| `sub` | bytes | Non-empty; UTF-8 at the gate |
| `iss` | text | Equals the configured issuer URI |
| `aud` | array of text | Contains the configured audience |
| `iat`, `nbf`, `exp` | int (Unix s) | From the database clock at issuance; `exp > iat`, `exp > nbf`; `exp - iat = 600` |
| `jti`, `rid` | bytes(16) | Random. `rid` is the allowlist/revocation key |
| `pol` | text | Non-empty policy reference; the policy's issuer MUST equal `iss` |
| `ctx` | bytes(32) | Zero in v3 issuance |
| `cst` | map | MUST contain `tenant` (the configured tenant), `grant` (32 lowercase hex) and `application_id` |

The gate also requires an authoritative state check (§9).

## 5. Hybrid request proof

**Encoding:** `0x03 ‖ timestamp_ms (u64) ‖ nonce (16) ‖ dual signature (3373)` = 3398 bytes. This is base64url-encoded to exactly 4531 characters; any other length, a version other than 3, or a non-canonical encoding is rejected.

**Transcript:**

```
"QAuth/hybrid-request/v3\0" ‖ 0x03 ‖ timestamp_ms (u64) ‖ nonce (16) ‖ client key_id (32)
‖ len32(method) ‖ len32(target) ‖ body_present (u8 0|1) ‖ SHA-256(body or empty)
‖ SHA-256(binding_string)
```

- `method`: 1–32 bytes of `A–Z` or `-`, the actual HTTP method.
- `target`: the exact external `https://` URL including the query, ≤ 8192 bytes, with no `#`, spaces or control bytes.
- Absent and empty bodies are distinct.
- **Freshness:** `|now - timestamp| ≤ 60 s` at verification.
- **Replay:** the nonce MUST be consumed in the authoritative store, scoped to (tenant, issuer, client key_id), and retained at least until `timestamp + 60 s`. Retention is safe only behind the watermark in `POSTGRES-SECURITY-STATE.md`.

**Purposes.** `binding_string` separates uses; a proof for one purpose never verifies for another:

| Use | `binding_string` | method / target | body |
|---|---|---|---|
| Resource request | The encoded access token | Actual request method and target | Actual body |
| Code exchange | `QAuth/code-exchange/v3` | `POST` / token endpoint | Exchange transcript (§6) |
| Refresh | `QAuth/refresh/v3` | `POST` / token endpoint | Session transcript (§6) |
| Logout | `QAuth/logout/v3` | `POST` / token endpoint | Session transcript (§6) |
| Key enrollment | `QAuth/key-enrollment/v3` | `POST` / issuer URI | `len32(tenant) ‖ len32(issuer) ‖ len32(application_id)` |

## 6. Authorization code, PKCE, sessions

- **PKCE.** S256 only (RFC 7636): the verifier is 43–128 characters from `[A-Za-z0-9-._~]`, and `challenge = base64url(SHA-256(verifier))`. The generated verifier is 32 random bytes in base64url.
- **Code.** 32 random bytes in base64url. It is stored only as `SHA-256("QAuth/authorization-code/digest/v3\0" ‖ raw32)`. It lives 60 s and is single use.
- **Exchange transcript:**

  ```
  "QAuth/authorization-code/exchange/v3\0" ‖ len32(tenant) ‖ len32(issuer) ‖ len32(application_id)
  ‖ len32(redirect_uri) ‖ len32(challenge) ‖ code_digest (32)
  ```

  Each field is 1–2048 bytes. The redirect URI is HTTPS and exact.
- **Refresh secret.** 32 random bytes in base64url, stored only as `SHA-256("QAuth/refresh-secret/digest/v3\0" ‖ raw32)`. It rotates on every use. A freshly authenticated presentation of a consumed secret revokes the whole grant; an exact replay of an earlier proof is only denied.
- **Session transcript:**

  ```
  "QAuth/session-operation/v3\0" ‖ len32(tenant) ‖ len32(issuer) ‖ len32(application_id)
  ‖ len32(purpose) ‖ refresh_digest (32)
  ```

- **Lifetimes:** access token 600 s; grant 30 days absolute; session idle 7 days (capped by the absolute limit); code 60 s; proof window ±60 s; identity assertion ≤ 120 s.

## 7. Trusted identity handoff

**Encoding:** `base64url(json) "." base64url(dual signature)`. Exactly one `.` is allowed, and both parts MUST be canonical base64url.

**Signed message:** `"QAuth/trusted-identity-handoff/v3\0" ‖ u32(len(json)) ‖ json`, where `json` is 1–8192 bytes.

**JSON object.** Unknown fields are rejected. The fields are `adapter`, `issuer`, `tenant`, `subject`, `application_id`, `redirect_uri`, `audience`, `policy_ref`, `client_id` (64 lowercase hex), `code_challenge`, `assertion_id` (32 lowercase hex), `issued_at` and `expires_at`. The lifetime is at most 120 s.

**Signer.** It is signed by a pinned adapter key pair whose key_id differs from the issuer's. The assertion ID is consumed atomically with code creation.

## 8. Client key enrollment

A key is enrolled only after an enrollment proof (§5) for the exact tenant, issuer and application, either by an operator (`qauth-admin enroll-key`) or through the OIDC adapter's ticket flow after the user authenticates and explicitly approves (`EXPERIMENTAL-OIDC-ADAPTER.md`). The proof is verified by the operator tool, and its nonce is consumed in the enrollment transaction. A key ID that was ever enrolled cannot be enrolled again. See `EXPERIMENTAL-CONTROL-PLANE.md`.

## 9. Authoritative state

Every acceptance MUST be confirmed by the authoritative store, the writer and never a replica:
- issued-token allowlist with exact `iat/nbf/exp`;
- active grant, subject, client and scope;
- token within grant expiry;
- nonce consumed.

A missing, unavailable or uncertain state check denies. Revocation is one-way. See `POSTGRES-SECURITY-STATE.md`.

## 10. Errors

Validation failures are deliberately indistinct to callers. The reference HTTP service maps them as follows:

| Status | Body | Meaning |
|---|---|---|
| 401 | `invalid_request` | Any token, proof, credential or assertion failure |
| 403 | `access_denied` | Policy denial |
| 400 | `invalid_request` | Wrong route shape or content type |
| 404 / 405 | — | Unknown route / method |
| 429 | — | Rate limited |
| 503 | `temporarily_unavailable` or `busy` | State unavailable, deadline or capacity |

No response distinguishes an unknown code, a replay, a revoked grant or an expired token.

## 11. Known gaps (open, tracked in HANDOFF.md)

- **Claims parsing.** Claims CBOR is not checked for canonical form, and unknown keys are ignored. Claims are issuer-produced, encrypted and dual-signed, so no third party can supply alternative encodings; a strict decoder is still preferred before any external review.
- **Header timestamp.** `created_at_ms` is authenticated but not compared with the claims.
- **Device and IP binding.** They are defined but not populated by v3 issuance.
- **ML-DSA conformance.** Only signature verification is checked against NIST ACVP vectors. FIPS 204 key generation and signing answer tests need a provider exposing seeded key generation and deterministic signing; the current provider does not.
- **Not done:** MSRV and cross-platform testing, fuzzing, independent cryptographic review and an interoperable second implementation.

## 12. Conformance evidence

`rust/tests/conformance_vectors.rs` runs published external vectors through the pinned providers and QAuth's own wrappers. It runs in every `cargo test` and needs no database.

| Vector set | Covers |
|---|---|
| NIST ACVP ML-DSA-65 sigVer (external, pure) | 15 vectors; upstream commit recorded in `tests/vectors/` |
| RFC 8032 TEST 1 | Ed25519 |
| draft-irtf-cfrg-xchacha-03 A.3.1 | XChaCha20-Poly1305, including tamper and AAD rejection |
| RFC 7636 appendix B | PKCE S256 |
| Key-ID derivation | Recomputed independently from published keys |

Development-run result on 2026-12-14: all pass. This is not FIPS validation, and it is not evidence about QAuth's protocol security.
