# Issuer-key compromise propagation (R2, experiment R2-F1)

**Question.** `QAuthState.tla` proves S3 `NoAcceptanceAfterCompromise` with one global `keyOk` flag that every service instance sees at the instant of compromise. Does the implementation behave like that?

**Answer before this change: no.** Each `qauth-http` process verifies tokens against its own in-memory keyring, refreshed by a periodic keystore reload (`QAUTH_KEYSTORE_RELOAD_SECONDS`, default 30). A failed reload keeps the previous ring; `/readyz` turns 503 only after three missed intervals, and a reachable instance still serves. So after `qauth-keys retire --compromised`:

- every instance kept accepting tokens under the compromised key until its next successful reload;
- an instance whose reloads kept failing kept accepting indefinitely;
- the authoritative key registry (migration 0010) already held the sticky `compromised` flag, in the same database the gate calls on every request, but the gate never read it.

This matters under **issuer-host compromise**: an attacker holding the issuer signing key **and** the issuer database role can allowlist forged tokens in `issued_tokens`. (A stolen key alone is not enough, because the allowlist refuses tokens the issuer never registered.) Key retirement is the containment step for that case, and stale instances defeated it.

**Change (migration 0012).** `authorize_request_keyed()` reads the registry row for the key ID taken from the *verified* token header, inside the same atomic transaction as the nonce reservation and revocation checks, and refuses when the key is compromised or past `verify_until`. `FOR SHARE` on the registry row serializes with `admin_record_issuer_key()` (`FOR UPDATE`). The resource role is granted only the keyed function. This adds no network round trip: it is one indexed primary-key read in the existing call.

## Model

`QAuthKeyProp.tla` refines `QAuthState.tla` with:

- `keyOk`: the authoritative registry status;
- `ring[i]`, `issuerRing`: local keyrings;
- `Reload(i)`, `IssuerReload`: successful reloads (a failed reload is the absence of a step, so the model needs no fairness);
- `Forge(t)`: tokens allowlisted by an attacker in control of the issuer host after compromise;
- `KeyCheckDb`: whether the atomic gate reads the registry.

Added properties:

- **S3w** `AcceptAfterCompromiseOnlyWhileStale`: any acceptance after a compromise comes from an instance that has not reloaded since.
- `NoForgedAcceptance`: no attacker-minted token is ever accepted.

Finite instance: as `MCQAuthState` (2 instances, 3 nonces, 2 tokens on 2 grants, refresh generations 0–2), plus one forged token.

## Results

Two independent checkers were used (TLC was run on two platforms: the owner's Mac with Java 11, and the Linux research host with Java 21; the counts were identical):

- **TLC** `2026.12.13.190036 (rev 5b5eae3)`, the official `tla2tools.jar` (SHA-256 `a44d1d017b5f3c3c3e55434793e4ab35e740d08f3da2327b4733a184f90ed8b6`, Java 11, 4 workers, owner's Mac);
- **`independent-checker/qmc.py`**: a stdlib-only breadth-first explicit-state checker written for R2 and run on the isolated Linux research host.

**qmc.py validation.** On the original model, `qmc.py` reproduces TLC's recorded run exactly: **144,896 distinct states, 795,649 generated, depth 13**. Each of the three original negative controls fails on the same property TLC reported (`RAW-EVIDENCE/key-propagation/qmc-repro.jsonl`).

| Configuration | Gate | Expected | TLC | qmc.py |
|---|---|---|---|---|
| `KP-local-S3` | local ring only (pre-0012) | **fail** S3 | S3 violated, depth 5 | S3 violated: Issue → Compromise → stale instance accepts |
| `KP-local-S3w` | local ring only | S3w holds | no error, **6,699,776 distinct**, depth 17 (45,559,425 generated¹) | no error, **6,699,776 distinct**, depth 17 (45,532,353 generated) |
| `KP-db-S3` | registry in the atomic txn (0012) | S3 + NoForgedAcceptance hold | **no error, 1,231,616 distinct, 8,338,881 generated** | **no error, 1,231,616 distinct, 8,338,881 generated**, depth 17 |
| `KP-db-cache-ignores-key` | 0012, cache skips the key check | still holds (defence in depth) | no error, 1,231,616 distinct (8,346,945 generated¹) | no error, 1,231,616 distinct (8,338,881 generated) |
| `KP-db-nonatomic` | 0012 but check/reserve split | **fail** S2 | S2 violated | S2 violated |

¹ **Generated** counts explained exactly. TLC enumerates a disjunction inside an action as separate branches. When both disjuncts hold (`ring[i] \/ ~CheckKeyOnHit` with the cache check off; `~KeyCheckDb \/ keyOk` before compromise in the local configurations), TLC generates the same successor twice. `qmc.py` generates it once. Adding those double-branch successors to `qmc.py`'s count gives TLC's figure to the state: 8,338,881 + 8,064 = 8,346,945, and 45,532,353 + 27,072 = 45,559,425. For `KP-db-S3` the extra is 0 (`RAW-EVIDENCE/linux-dev-run/branch-count.txt`). TLC's per-action coverage confirms that only `Request` differs. Distinct states, depths and verdicts were identical throughout.

So the pre-0012 implementation satisfies only the weaker S3w: exposure is bounded by reload success. With 0012 the strong S3 holds even when local keyrings are stale and the compact cache ignores the key. Atomicity of the gate is still required (the non-atomic control fails).

## Executed evidence (development run, owner's Mac, PostgreSQL 14)

| Run | Setting | Result |
|---|---|---|
| `tests/postgres_state.rs::issuer_key_compromise_gate` | unregistered key, registered key, other key, open compromise transaction, planned retirement, role boundary, malformed key ID | pass: the racing authorization is observed blocked on the registry row lock (`pg_stat_activity` wait_event_type = Lock), then refused after the compromise commits; other keys unaffected; compromise sticky; resource role cannot call the unkeyed function |
| `research/experiments/run-e2e.sh` with `QAUTH_KEYSTORE_RELOAD_SECONDS=3600` (0012) | 2 instances, warm full and compact verifications, then `qauth-keys retire --compromised` | **refused within 0.2 s** (including the CLI run); later full and compact on both instances: 401 ×4. All other e2e experiments pass; audit chain intact (`RAW-EVIDENCE/key-propagation/e2e-fix-reload3600-results.json`) |
| Same harness, same binaries, keyed function replaced in the disposable DB by a pass-through (pre-0012 semantics) | as above | **`cached verification survived key compromise`**: still accepted after 80 polls / 8 s (`e2e-control-reload3600.txt`) |

## Limits

- Bounded model; the atomicity of the SQL function is an assumption, as in the original model.
- Keys absent from the registry (legacy key-file mode) are not covered; keystore mode registers every key.
- Compromise is effective from the **registry** update. `qauth-keys retire` re-seals the keystore file first and then records the registry change, so the operator's step is complete only when both succeed.
- Not covered: tokens accepted before the compromise commits, or a compromise of the database itself.
- Development evidence only (PostgreSQL 14, no Docker), not qualification.
