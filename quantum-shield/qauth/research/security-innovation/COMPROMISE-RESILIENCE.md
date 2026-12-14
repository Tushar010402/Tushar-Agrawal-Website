# Compromise-resilient authentication (Track B)

**Question:** can QAuth keep protecting critical transactions when one security component or trust domain fails?

**Scope:** this document is the public, standards-based part of Track B: the explicit single-component compromise matrix, and the resolution of the hybrid-signature separability concern using the **standardized** RFC 10073 composite. The independent-authorization mechanism for high-risk operations (requiring more than one trust domain to approve) is Track D and is developed in the owner's local-only workspace, because it is potentially patentable and this repository is public.

Evidence class: **A** assumption, **An** analysis, **T** tested/demonstrated, **M** model-checked.

## 1. Single-component compromise matrix

Each row assumes exactly one component is compromised and everything else is honest.

| # | Compromised component | What the attacker gains | Still prevented | Fails | Evidence |
|---|---|---|---|---|---|
| 1 | **Classical algorithm** (Ed25519 broken, e.g. by a quantum computer) | Forge Ed25519 signatures | Token/proof forgery: the ML-DSA half is still required (EUF-CMA from ML-DSA) | Nothing that relied on ML-DSA | An (hybrid EUF-CMA, RFC 10073 §1.3) |
| 2 | **Post-quantum algorithm** (ML-DSA broken by cryptanalysis) | Forge ML-DSA signatures | Forgery: the Ed25519 half is still required | Post-quantum assurance of past-but-unexpired tokens | An |
| 3 | **One of the two issuer component private keys** (e.g. the Ed25519 key leaks, ML-DSA key does not) | One signature half | **Token forgery, IF the two component keys are held in separate trust domains** (needs both private keys to make a full signature) | Nothing, under key compartmentalization | T (§3) + An |
| 4 | **Issuer signing service holding BOTH private keys** | Both halves | — | **Arbitrary token issuance.** Not tolerated by signatures alone | An |
| 5 | **Identity provider (OIDC IdP)** | Assert any subject's identity | Per-request proof of possession (attacker still needs client keys), live policy, revocation | **Identity**: attacker can start sessions as any user | An + T (adapter tests) |
| 6 | **One resource-server instance** | Accept/deny locally; see tokens it is shown | **Impersonating a client against OTHER instances**: the RS verifies *asymmetric* proofs and holds no client or issuer private key, so it cannot forge a client authenticator usable elsewhere | That instance's own local decisions | An + T (distributed replay) |
| 7 | **Stolen access token** | The token bytes | Use without the client keys (hybrid PoP) | — | T (R1 demo) |
| 8 | **Stolen refresh token** | The secret | Use without the session proof; reuse revokes the grant | — | T (R1 + concurrency) |
| 9 | **Client device (keys extracted)** | Full client identity | — until revocation | **Impersonation of that client.** Fundamental to PoP | An; mitigations: hardware keys (out of scope), short lifetimes, revocation |
| 10 | **Database restore / rollback** | Replay pre-restore proofs | Refused by the restore fence; grants optionally all revoked | — | T (postgres_audit) |
| 11 | **Malicious operator (no DB superuser)** | Audited control-plane actions only | Silent tampering: hash-chained audit, EXECUTE-only roles | — | T (postgres_audit) |
| 11b | **Malicious operator (DB superuser)** | Can disable triggers | — | Prevention. But tampering is **detected** by `audit_verify_chain` | T (tamper + truncation detected) |

### Two defensible, useful properties fall out of this matrix

**P1 — Component-key compartmentalization (row 3).** Because a full QAuth signature requires *both* the Ed25519 and the ML-DSA private key, compromise of one does not allow forgery. If the two component keys are stored in **separate trust domains** (for example ML-DSA in an HSM and Ed25519 in a separate software module, or two different KMS tenants), an attacker must breach both to mint tokens. QAuth's keystore today generates and seals the two component keys **together**, so this property is available but not yet realized; see §4.

**P2 — Asymmetric proof of possession contains a compromised resource server (row 6).** A resource server verifies client proofs with public keys only. It never holds a secret that could forge a client's authenticator. So a compromised RS cannot replay or forge a client's request against another instance. This is **not** true of a symmetric session-key design, where any server holding the session key can forge the client's authenticators. This is the central reason to keep the asymmetric profile available and independently enforced (it is also the key caveat for the Track C session work).

## 2. The separability concern, resolved with a standardized construction

R1's threat model flagged that QAuth's current AND-composition offers only **weak** non-separability (RFC 9955): each component signs essentially the same transcript, so a component signature could in principle be reused by a verifier that checks the same bytes under the same key standalone. The fix is the **standardized** RFC 10073 composite, not a custom combiner.

### What RFC 10073 does (id-MLDSA65-Ed25519-SHA512)

```
M' = "CompositeAlgorithmSignatures2025" || "COMPSIG-MLDSA65-Ed25519-SHA512"
     || len(ctx) || ctx || SHA-512(M)
signature = ML-DSA.Sign(skM, M', ctx = Label) || Ed25519.Sign(skE, M')
```

The decisive detail: the **ML-DSA component is signed with its context set to the composite Label**. A generic ML-DSA verifier (empty context) therefore cannot accept the extracted component.

### Demonstrated (`RAW-EVIDENCE/composite/separability.jsonl`)

| Property | QAuth current | RFC 10073 composite |
|---|---|---|
| ML-DSA half accepted by a generic empty-context verifier over its signed message | **yes** (separable) | **no** over M', **no** over M; accepted only with ctx = Label |
| Ed25519 half accepted by a generic verifier over its signed message | yes | yes (unchanged) |

The composite upgrades the **post-quantum** component from separable to bound (the "limited strong non-separability for the ML-DSA component" of RFC 10073 §9). The classical half remains weakly non-separable in both — the composite does not claim to fix that, and neither do we.

### Conformance (`RAW-EVIDENCE/composite/conformance.jsonl`)

Our implementation was checked against the **official LAMPS WG test vector** for `id-MLDSA65-Ed25519-SHA512` (`lamps-wg/draft-composite-sigs`):

- our verifier accepts the official signatures byte-for-byte, both empty-context and with-context (14/14 checks pass);
- the public key we derive from the vector's private key equals the vector's public key;
- context binding, message tamper and component-stripping are all rejected;
- our signer's output round-trips. The published vectors use **randomized** ML-DSA, so our deterministic signature bytes differ from the published ones; the conformance claim is therefore **byte-exact verification** plus a validated signer, not reproduction of the published signature bytes.

### Cost (HB1)

| | QAuth current AND-composition | RFC 10073 composite |
|---|---|---|
| Signature size | 3,373 bytes (3,309 + 64) | **3,373 bytes (identical)** |
| Public key size | 1,984 bytes | **1,984 bytes (identical)** |
| Primitive operations per verify | 1 ML-DSA + 1 Ed25519 | 1 ML-DSA + 1 Ed25519 |
| Extra work | — | one SHA-512 over M + a ~127-byte M' framing |

**HB1 is supported:** the composite gives the ML-DSA component non-separability at **zero size cost** and a negligible CPU cost (one SHA-512 beside a ~130 µs ML-DSA verify), using a Standards-Track construction with official test vectors and independent implementations.

## 3. Verification that one leaked component key cannot forge

A full composite (or QAuth-current) signature requires producing both halves. An attacker holding only the Ed25519 private key cannot produce a valid ML-DSA half, and vice versa; composite verification requires both. This is immediate from the construction (both halves are checked) and is the basis of P1. It is **not** a novel claim — it is the standard hybrid-combiner property — but it becomes a deployable control only with the compartmentalization of §4.

## 4. Recommendations (need owner decision; nothing changed in production)

1. **Adopt the RFC 10073 composite binding for QAuth v4**, as a new wire version and a separate, independently enforced profile. Keep v3 available; **no automatic downgrade**. This closes the PQ-side separability concern with a standardized, vector-tested construction at zero size cost.
2. **Compartmentalize the two issuer component keys** (P1): store ML-DSA and Ed25519 private keys in separate trust domains so one breach cannot mint tokens. This is an architecture and KMS/HSM decision (an existing open item).
3. **Keep the asymmetric per-request proof** as the default for high-value operations (P2): it contains a compromised resource server in a way symmetric session keys cannot.
4. The **independent-authorization mechanism** for high-risk transactions (two trust domains must approve) is Track D, developed privately; it addresses rows 5 and 9, where a single compromise is otherwise not tolerated.

## 5. Limitations

- The matrix assumes a single compromise. Colluding compromises (for example IdP + client device) are out of scope and are **not** claimed to be tolerated.
- P1 requires key compartmentalization that is not yet implemented.
- The composite's EUF-CMA and non-separability properties are those stated by RFC 10073; they are **not** independently re-proven here. SUF-CMA is explicitly **not** provided (RFC 10073 §1.3), consistent with QAuth not relying on signature uniqueness.
- No claim is made about protection against complete endpoint compromise or colluding authorities.
