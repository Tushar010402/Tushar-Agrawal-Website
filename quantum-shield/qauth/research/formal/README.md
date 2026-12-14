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

## Status

The model and configurations are written. **TLC has not been run yet.** On the development machine, running the downloaded `tla2tools.jar` was refused by the session's permission policy, so this needs to be run with owner permission.

Until it runs, none of S1–S6 counts as model-checked. The repository's tests remain the evidence:

- the PostgreSQL concurrency races (10 out of 10 repeated runs passed);
- the distributed-replay and revocation experiments in `research/experiments/`.

## Scope and limits

- The model is a bounded abstraction, not a proof for unbounded instances, nonces or tokens.
- It does not model clocks, proof expiry windows, the retention watermark or restore fencing. Those are covered by `postgres_retention` and `postgres_audit` tests.
- Atomicity of the SQL function is an **assumption** of the safe configuration, justified by PostgreSQL transaction semantics and tested by concurrency races. It is not proven by this model.
