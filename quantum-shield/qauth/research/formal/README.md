# Formal model of QAuth authoritative state (TLA+)

`QAuthState.tla` models the state machine behind resource authorization:

- shared single-use proof nonces (one PostgreSQL database for all instances);
- grant revocation through logout, refresh-secret reuse and withdrawal;
- refresh rotation with reuse detection;
- per-instance verification caches (the experimental compact presentation);
- issuer-key compromise.

Cryptography is abstracted to "valid proof by the bound client" or not. The model checks state transitions, not signature schemes.

## Properties

| ID | Property | Kind |
|---|---|---|
| S1 | `NonceSingleUse`: a proof nonce is accepted at most once across all instances | invariant |
| S2 | `NoAcceptanceWhenRevoked`: no acceptance while the grant is revoked | invariant |
| S3 | `NoAcceptanceAfterCompromise`: no acceptance, full or by cached reference, after the issuer key is compromised | invariant |
| S4 | `CompactNeedsPriorFull`: a compact acceptance follows a full acceptance of the same token on the same instance | invariant |
| S5 | `ReuseRevokes`: presenting a spent refresh secret leaves the grant revoked | invariant |
| S6 | `RevocationPermanent`: revoked grants never become active again | action property |

## Configurations

| File | Atomic | CheckKeyOnHit | Expected result |
|---|---|---|---|
| `MC-safe.cfg` | TRUE | TRUE | all properties hold |
| `MC-control-nonatomic.cfg` | FALSE | TRUE | **must fail** S1/S2: a check and reservation split into two steps lets two instances accept the same nonce, or accept after revocation |
| `MC-control-cache-ignores-key.cfg` | TRUE | FALSE | **must fail** S3: a cache hit that skips the live key-window check accepts after compromise |

The two negative controls show that the model is sensitive to exactly the design decisions the implementation relies on:

- one atomic `check_and_consume` transaction (exercised by `rust/tests/postgres_concurrency.rs`);
- the live keyring lookup on every compact request (`qauth-http` `authorize_http`).

The finite instance in `MCQAuthState.tla` has two instances, three nonces, two tokens on two grants, and refresh generations 0–2.

## Running

TLC from the official TLA+ tools (`tla2tools.jar`, v1.8.0) on Java 11 or later:

```bash
java -XX:+UseParallelGC -cp tla2tools.jar tlc2.TLC -workers 4 -config MC-safe.cfg MCQAuthState.tla
java -cp tla2tools.jar tlc2.TLC -config MC-control-nonatomic.cfg MCQAuthState.tla           # expect a violation
java -cp tla2tools.jar tlc2.TLC -config MC-control-cache-ignores-key.cfg MCQAuthState.tla   # expect a violation
```

## Status: executed 2026-12-14

TLC version: `TLC2 Version 2026.12.13.190036 (rev: 5b5eae3)`, from the official tlaplus GitHub release asset `tla2tools.jar`. SHA-256 of the asset: `a44d1d017b5f3c3c3e55434793e4ab35e740d08f3da2327b4733a184f90ed8b6`. Java 11, 4 workers.

Raw output is in `research/security-innovation/RAW-EVIDENCE/formal/`.

| Configuration | Result | States | Notes |
|---|---|---|---|
| `MC-safe.cfg` | **No error**: S1–S6 hold | 795,649 generated, 144,896 distinct, depth 13 | Complete search of the finite instance |
| `MC-control-nonatomic.cfg` | **Violates S2** `NoAcceptanceWhenRevoked` (expected) | 457 distinct before the counterexample | Acceptance committed after a concurrent revocation |
| `MC-control-nonatomic-replay.cfg` | **Violates S1** `NonceSingleUse` (expected) | 1,513 distinct | Two instances pass the check before either reserves, so one nonce is accepted twice |
| `MC-control-cache-ignores-key.cfg` | **Violates S3** `NoAcceptanceAfterCompromise` (expected) | 876 distinct | Full acceptance, then compromise, then a compact acceptance |

The safe configuration passes, and each negative control fails on the property it was designed to break. The model is therefore sensitive to the two design decisions it is meant to check.

The first attempt to run TLC (during sprint R1) was refused by the session permission policy. The run above was made after the owner explicitly requested it.

## Key-compromise propagation (R2, 2026-12-14)

`QAuthKeyProp.tla` with `MCQAuthKeyProp.tla` and `KP-*.cfg` refine this model with per-instance keyrings, reloads and attacker-allowlisted tokens. The refinement shows that S3 held only in the abstraction, not in the code, until migration 0012. Details, TLC results and the independent checker are in [KEY-PROPAGATION.md](KEY-PROPAGATION.md).

### Check-to-commit window in transaction authorization (R3, 2026-12-14)

`QAuthTxnWindow.tla` + `TW-*.cfg`, written up in `TRANSACTION-WINDOW.md`. A general model of the gap between an authorization decision and the commit of its effect — the class R2-F1 belonged to. It was built to test whether the obvious fix for two measured counterexamples is sufficient. It is not: re-checking plus `FOR SHARE` closes approver validity and **still lets an expired intent execute**, because a row lock can pin mutable state but nothing can pin the clock. Expiry has to be tested inside the writing statement. The model reproduces both measured counterexamples before any conclusion is drawn from it.

## Scope and limits

- The model is a bounded abstraction, not a proof for unbounded instances, nonces or tokens.
- It does not model clocks, proof expiry windows, the retention watermark or restore fencing. Those are covered by `postgres_retention` and `postgres_audit` tests.
- Atomicity of the SQL function is an **assumption** of the safe configuration, justified by PostgreSQL transaction semantics and tested by concurrency races. It is not proven by this model.
