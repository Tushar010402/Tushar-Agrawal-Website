# Experimental: compact presentation for QAuth v3 resource requests

Status: **experimental, opt-in** (`QAUTH_EXPERIMENTAL_COMPACT=1` on `qauth-http`). It does not change the token format, the proof format or any transcript. It is not part of the canonical [QAUTH-V3.md](QAUTH-V3.md) until it has been independently reviewed. Research motivation and measurements: `research/BENCHMARK-RESULTS.md`.

## 1. Problem

A full v3 resource request carries four large fields:

| Field | Size |
|---|---|
| Access token | 5,219 characters |
| Request proof | 4,531 characters |
| Client Ed25519 public key | 43 characters |
| Client ML-DSA-65 public key | 2,603 characters |
| **Total (HTTP/1.1 field lines)** | **12,466 bytes** |

The token and the keys are identical on every request of a session. Only the proof must be fresh.

## 2. Mechanism

### Token reference

`ref = SHA-256(encoded access token)`, sent as unpadded base64url (43 characters):

```
Authorization: QAuth-Ref <ref>
```

The v3 request-proof transcript already ends with `SHA-256(encoded token)` (QAUTH-V3 §request proof). The same proof is therefore valid for a full and a referenced presentation of the same token. Compact presentation introduces no new signed structure and no new key.

### Client key ID

```
X-QAuth-Client-Key-Id: <base64url(key_id)>
```

This replaces `X-QAuth-Ed25519` and `X-QAuth-MLDSA65`. The key ID is `SHA-256("QAuth/Ed25519-ML-DSA-65/key-id/v3\0" ‖ ed25519 ‖ ml-dsa-65)`, which is collision-resistant over both public keys. The token binding commits to the key ID, so a cached key set is exactly the one the token is bound to.

### Verifier state

Each verifier process keeps two bounded caches.

**`TokenVerificationCache`** maps `ref` to the immutable result of one complete, successful verification:
- the validated claims;
- the proof binding;
- the issuer signing key ID;
- the validator fingerprint: `SHA-256` over the issuer key ID, `SHA-256(claims key)`, the expected issuer, the expected audience and the clock skew.

**`ClientKeyCache`** maps a key ID to the hybrid key set that authorized a request.

An entry is inserted only after a request has passed the whole gate:

- signature verification;
- decryption;
- claims;
- binding;
- request proof;
- policy;
- the atomic revocation and replay transaction.

A failed or partial authorization caches nothing.

## 3. What is reused and what is not

| Step | Full presentation | Compact presentation |
|---|---|---|
| Issuer signatures (Ed25519 and ML-DSA-65) and claims decryption | every request | **reused** from the cached verification of the identical token |
| Parsing the client public keys | every request | **reused** by key ID |
| Issuer key set still inside its verification window | every request | **every request**: retirement and compromise apply to cached entries immediately |
| Validator fingerprint equality | n/a | **every request** |
| exp / nbf / iat with skew, then strict `now < exp` | every request | **every request** |
| Tenant and grant claims, client and device binding, IP binding | every request | **every request** |
| Hybrid request proof over method, exact target, body digest and token digest | every request | **every request** |
| Policy evaluation (live, versioned) | every request | **every request** |
| Atomic revocation and nonce consumption in PostgreSQL | every request | **every request** |

The cache never holds an authorization decision. It holds only facts that cannot change for a given token: what the issuer signed, and what the token decrypts to.

## 4. Failure behaviour

A miss is never an acceptance. Each case gets the response below.

| Case | Response |
|---|---|
| Unknown reference, or the cache is disabled | 401 `{"error":"token_required"}` |
| Unknown key ID | 401 `{"error":"client_key_required"}` |
| A different validator fingerprint (another audience or claims key) | 401 `token_required` |
| Issuer key outside its window, or compromised | 401 `invalid_request` |
| A full cache | new results are simply not cached |

In the full cache case, expired entries are evicted first. Nothing already cached is trusted beyond its expiry.

A miss happens before the nonce is consumed. The client may therefore resend the **same proof** with the full token and keys, with no new signature. After that success the instance holds the verification. Each instance has its own cache. A fleet behind a load balancer converges after one full presentation per instance, and no verification state is shared between instances.

## 5. Security argument (informal; needs independent review)

1. **Equivalence of the accepted set.** A referenced request is accepted only if a full request with the identical encoded token was accepted earlier by the same process. Two further conditions apply: the same validator fingerprint, and an issuer key that is still valid. All time, binding, proof, policy, revocation and replay checks are then evaluated exactly as for a full request. SHA-256 collision resistance makes the reference identify exactly one encoded token.
2. **No new forgery surface.** An attacker who knows a reference (or the token) still needs both client private keys to produce a proof over the token digest. Stolen-token resistance is unchanged.
3. **Revocation and replay are never cached.** They are evaluated in the same PostgreSQL transaction as before.
4. **Key compromise.** The issuer key set named by the cached entry is looked up in the live keyring on every request. Retiring a key as compromised removes it within one keystore reload interval, and with it every cached verification signed by that key.
5. **Denial of service.** The caches are bounded (`QAUTH_COMPACT_CACHE_ENTRIES`, default 4,096) and filled only by fully authorized requests. An unauthenticated party cannot insert entries.
6. **Privacy.** The reference reveals no claims. It is linkable across requests to the same token, exactly like the token itself.

## 6. Measured effect

Development hardware; see `research/BENCHMARK-RESULTS.md` for method and uncertainty.

**Per-request authentication headers:**

| Transport | Full | Compact | Change |
|---|---|---|---|
| HTTP/1.1 | 12,466 bytes | 4,686 bytes | −62% |
| HTTP/2, default 4 KiB HPACK table | about 9.9 KB | about 3.7 KB | −62% |
| HTTP/2, 64 KiB HPACK table | about 3.6 KB | about 3.6 KB | none |

With the 64 KiB table both forms converge at the same size, because the fresh hybrid proof dominates.

**Server CPU per request:** the comparison harness also measures in-process verification without the database, where compact is markedly cheaper than full (about 55–60% less in the measured runs). End-to-end figures are recorded separately.

## 7. Non-goals and limitations

- The per-request hybrid proof (3,398 bytes raw) is unchanged and is now the dominant cost. Removing it would need a different session construction, such as a KEM-established request MAC key. That is out of scope and would require new cryptographic review.
- Caches are per process. A process restart costs one full presentation per active token.
- Client support is opt-in (`resource_headers` with `compact: true` in `qauth-client-v3`). SDK wrappers pass the flag through unchanged.
