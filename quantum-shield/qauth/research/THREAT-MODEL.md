# QAuth v3 research threat model

Scope: QAuth v3 as implemented on branch `qauth/security-hardening-20261213`, including the experimental compact presentation and the synthetic payments demonstration. This is a development threat model. It is **not** a security proof or an independent review.

Citations `[n]` refer to the reference list in `research/sources/prior-art-notes.md`.

## 1. Assets

| Asset | Where it lives |
|---|---|
| Issuer signing keys (Ed25519 and ML-DSA-65) and claims-encryption keys | sealed keystore, KEK-wrapped |
| Client hybrid private keys | client device; sealed identity file or OS keychain |
| Access tokens, refresh secrets, authorization codes | in transit; digests only in PostgreSQL |
| Authoritative state: replay records, grants, revocations, policies, audit chain | PostgreSQL behind SECURITY DEFINER functions |
| Integrity of authorized transactions (synthetic payments: amount, currency, recipient, reference) | request body, bound by the request proof |

## 2. Adversaries

| ID | Adversary | Capabilities |
|---|---|---|
| A1 | Network attacker | reads and modifies traffic outside TLS termination; replays captured requests |
| A2 | Token thief | holds access tokens, references and proofs (logs, browser leak, compromised proxy), but not the client private keys |
| A3 | Harvest-now / forge-later | records traffic now; later breaks one signature family (a cryptographically relevant quantum computer against Ed25519, or a cryptanalytic break of ML-DSA) |
| A4 | Malicious or compromised service instance | one of several resource-server instances |
| A5 | Database or availability disruption | database outage, restart, restore from backup |
| A6 | Insider with database access | can disable protections only by breaking out of the runtime roles |

Out of scope:
- compromise of the client device (keys extracted);
- compromise of the issuer keystore and KEK together;
- TLS termination compromise of confidentiality;
- side channels in the third-party crypto implementations (PQClean ML-DSA, ed25519-dalek, RustCrypto).

## 3. Threats, mitigations and evidence

Evidence types:
- **P** = proven (none at present);
- **M** = model-checked (pending, see `research/formal/README.md`);
- **T** = tested (unit, property, integration or experiment);
- **A** = assumption.

| # | Threat | Mitigation | Evidence |
|---|---|---|---|
| T1 | Stolen token used by A2 | Token bound to the client hybrid key ID; every request needs a fresh hybrid proof by both client keys | T: e2e `demo` "stolen token" cases; unit `request::tests` |
| T2 | Replay of a captured request (same or other instance) | 128-bit nonce in the signed transcript, consumed atomically in shared PostgreSQL together with the revocation check; 60 s window | T: `postgres_concurrency` (8 racers); e2e `distributed_replay` (8 copies across 2 instances); M pending (S1) |
| T3 | Modified amount or recipient (body tampering) | Transcript includes presence flag and SHA-256 of the exact body bytes; the payment handler parses the body only after authorization | T: e2e `demo`; harness `body_tamper_refused`; unit compact test |
| T4 | Request redirection (method, host, path or query changed) | Exact method and exact HTTPS target (including the query) in the transcript; the server uses its configured target, never the Host header | T: unit `hybrid_gate_requires_binding_policy_and_fresh_proof` |
| T5 | Use after logout, refresh reuse or withdrawal | Revocation checked in the same transaction as nonce consumption on every request, cached or not | T: `postgres_state`, e2e `revocation_under_load`; M pending (S2, S5, S6) |
| T6 | Cached verification outliving an issuer key compromise | Compact path re-checks the live keyring window on every request; the authoritative key registry is checked inside the atomic authorization transaction (migration 0012), so a recorded compromise applies on every instance at once, whatever its local keyring holds | T: e2e `key_compromise` at a 3600 s reload interval (refused within 0.2 s; pre-0012 control still accepted after 8 s); M: `research/formal/KEY-PROPAGATION.md` |
| T7 | Cache poisoning (inserting forged verifications) | Inserted only after a fully successful authorization; keyed by SHA-256 of the exact token and the validator fingerprint | T: unit `compact_reference_requires_a_prior_full_success…` |
| T8 | Cache exhaustion (memory DoS) | Bounded caches, filled only by authorized requests; when full, expired entries go and nothing else is cached | T: unit `verification_caches_are_bounded` |
| T9 | Fail-open when the database or policy store is unavailable | Errors become 503; no decision without the authoritative transaction; the policy snapshot has a maximum staleness | T: e2e `fail_closed` (database stopped mid-run); `postgres_policy` |
| T10 | Restore from backup resurrecting replay or revocation state | Restore fence: refuse proofs within the window, optionally revoke all grants; audit chain | T: `postgres_audit` |
| T11 | Downgrade to a classical-only (or PQ-only) signature | No algorithm negotiation: wire version 0x03 fixes Ed25519 AND ML-DSA-65; both must verify; exact length checks | T: e2e "Ed25519 component zeroed" and "ML-DSA-65 component zeroed"; property tests (single-byte changes) |
| T12 | Header-size limits at proxies breaking authentication | 12.5 KB full or 4.7 KB compact over HTTP/1.1; every field under 8 KB (nginx and Apache per-field defaults [56][57]) | T: size harness; the deployment template sets `large_client_header_buffers` |
| T13 | Token or proof leakage via logs or metrics | Access logs record route, status and duration only; the harness greps service logs for tokens, references and proofs | T: `run-e2e.sh` log scan; existing `mac-validation.sh` checks |
| T14 | Insider rewriting audit history | Append-only trigger plus hash chain with a head; auditor-only verification | T: `postgres_audit` (tamper and truncation detected) |

## 4. Hybrid signature resilience (research direction D)

### Construction

Each QAuth signature (token envelope and request proof) is the pair `σ = (σ_Ed25519, σ_ML-DSA-65)`:

- both components sign the identical, domain-separated message;
- verification requires **both** to verify (AND-composition);
- the public keys are fixed by a key ID that hashes both keys under the label `QAuth/Ed25519-ML-DSA-65/key-id/v3`;
- Ed25519 uses `verify_strict` (rejects non-canonical and small-order encodings);
- ML-DSA uses the FIPS 204 pure variant with an exact 3,309-byte length;
- encoded proofs must be canonical base64url of an exact length.

### What holds

1. **Unforgeability if either component holds.** An adversary who can forge only one family still cannot produce a full pair. This is the standard EUF-CMA argument for AND-combiners [26]. RFC 10073 states it for composite ML-DSA [24]. It assumes independent key generation and that both components verify on the same message, which QAuth does.
2. **Harvest-now / forge-later (A3).** Authentication is an online property. A recorded proof expires after 60 s and its nonce is single-use, so a later break of Ed25519 gives no authority over past sessions. For future sessions, ML-DSA-65 alone still prevents forgery. QAuth claims post-quantum **authentication**, not post-quantum **confidentiality**. Transport confidentiality depends on the TLS configuration, which should use the X25519MLKEM768 hybrid key exchange (RFC 10024 [30]). Encrypted token claims use XChaCha20-Poly1305 with a 256-bit key, which is not exposed to Shor's algorithm.
3. **No downgrade by negotiation.** There is no algorithm field to strip. A different combination would need a new wire version, which v3 verifiers refuse.

### What does not hold, or needs review

1. **Strong unforgeability (SUF-CMA) is not claimed.** RFC 10073 states that composite ML-DSA does not offer SUF-CMA [24]. QAuth does not rely on signature uniqueness: replay protection keys on the signed nonce, not on the signature bytes, and token references hash the full encoded token. This dependency should be confirmed by review.
2. **Separability / stripping [26].** QAuth concatenates components without a composite artifact in the signed message beyond its domain labels. Someone could strip one component and present it to a different verifier that accepts that key alone on the same message. That fails only if no such verifier exists. Two mitigations are in place, but neither is proven:
   - **QAuth-only keys:** the key types are not exported for other uses.
   - **Hybrid-specific labels:** every QAuth message begins with a hybrid-specific label (`QAuth/hybrid-request/v3`, …).

   These give at most **weak non-separability** in the RFC 9955 sense. Strong non-separability would need each component to sign a message naming the other component's algorithm and key, as the composite constructions do (`CompositeAlgorithmSignatures2025` prefix [25a]). This is the main candidate for a v4 change and needs cryptographer review.
3. **Implementation assurance.** `pqcrypto-mldsa =0.1.2` (PQClean) passes the published ACVP sigVer vectors in this repository. Key generation and signing vectors cannot be run against that crate's API (open item). Passing vectors is not FIPS 140-3 validation.
4. **Algorithm agility** is version-based, not negotiated. Moving to ML-DSA-87, FN-DSA (FIPS 206 not final [28]) or a composite encoding needs a new wire version, plus a key-rotation and token-lifetime overlap, which the keystore windows already support.

## 5. Compact presentation: specific threats

| Threat | Analysis |
|---|---|
| A reference identifies the wrong token | SHA-256 collision resistance: one reference, one encoded token |
| Reference accepted by an instance with different trust | Validator fingerprint (issuer key ID, claims-key digest, issuer, audience, skew) must match exactly |
| Cross-instance inconsistency | Each instance trusts only its own verifications. A miss returns `token_required` (401) before nonce consumption, never an acceptance |
| Revocation, replay or policy staleness via the cache | Not cached; evaluated per request (table in `spec/EXPERIMENTAL-COMPACT-PRESENTATION.md` §3) |
| Linkability | Same as the token itself; the reference adds no new identifier |

## 6. Residual risks and assumptions

- **A:** PostgreSQL serializes the `check_and_consume` transaction (atomicity). This is tested by concurrency races but not proven.
- **A:** Server clocks are within the configured skew. The retention watermark refuses the clock high-water case.
- **A:** The deployment canonicalizes the external target URL identically at the proxy and the service. Misconfiguration causes false refusals, not acceptances.
- **Availability:** every resource request needs the database (deliberately fail-closed). The database is therefore the availability bottleneck and needs high availability (`deploy/RUNBOOK.md`).
- **Client key extraction (out of scope)** defeats proof of possession for that client until the key is withdrawn.
- **Independent cryptographic review** and a **patent review** are required before any public claim (`research/NOVELTY-ASSESSMENT.md`).
