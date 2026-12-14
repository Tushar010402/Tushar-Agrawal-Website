# The check-to-commit window in transaction authorization (R3, Session B)

A general formal result about a defect class QAuth has now met twice, and about a fix that looks obviously sufficient and is not.

## The class

An authorization decision is taken at one moment; its effect commits at another. Everything checked at the first moment is a claim about a world that may have changed by the second. The gap is usually invisible in tests, because tests do not interleave — and it is usually not bounded by the system, because the wait is a lock wait, and lock waits grow with load and can be lengthened deliberately by anyone able to contend for the same lock.

QAuth met this class in R2 as **R2-F1**: resource instances honoured issuer-key compromise only at their next keystore reload, so a compromised key kept working. Migration 0012 fixed it by moving the key-status check inside the atomic gate. See `KEY-PROPAGATION.md`.

Session B met it again in R3, in the separate transaction-authorization work, as two measured counterexamples: a deactivated approver still authorized a transaction, and an expired intent still executed. Those were found empirically. This specification exists to answer what measurement cannot: **is the obvious fix sufficient, or does the window only move?**

## The model

`QAuthTxnWindow.tla` models the *order* of events, not cryptography. Signature verification is assumed perfect and an approval counts only if the approver is active; nothing here says anything about the strength of any signature scheme. Five flags switch the mechanisms under test:

| Constant | Models |
|---|---|
| `RecheckAtCommit` | re-validating the decision after taking the lock |
| `LockBlocksDeactivation` | re-reading the approver rows `FOR SHARE` |
| `AtomicRecheck` | whether the re-check and the write are one step or two |
| `TimeCheckedAtWrite` | putting the expiry predicate *into* the writing statement |
| `Expiry`, `Required` | the intent's validity window and the approval threshold |

Two invariants, both stated about the instant the effect commits, because that is the only instant a ledger cares about:

- `S4_ApproversValidAtCommit` — enough of the counted approvers are still active when the effect lands.
- `S9_NotExpiredAtCommit` — the effect lands inside the intent's validity window.

**Model validation comes first.** With every mechanism off, the model must reproduce both measured counterexamples. It does. A model that cannot reproduce what was observed is not evidence about what was not.

## Results

TLC `2026.12.13.190036` (jar sha256 `a44d1d01…`), 3 approvers, threshold 2, `Expiry = 2`, `MaxTime = 3`.

| re-check | `FOR SHARE` | re-check atomic with write | expiry in the writing statement | S4 | S9 |
|---|---|---|---|---|---|
| no | no | — | no | **violated** | **violated** |
| no | yes | — | no | **violated** | **violated** |
| yes | no | yes | no | holds (1026 distinct) | holds |
| yes | no | no | no | **violated** | **violated** |
| yes | yes | no | no | holds (1274 distinct) | **violated** |
| yes | yes | no | yes | holds (1082 distinct) | holds |

## What it shows

**1. Row locking alone is not a fix.** Rows 1 and 2 are identical: with no re-check there is nothing to lock against. `FOR SHARE` is not a substitute for looking again.

**2. Re-checking alone is not a fix either.** Row 4 is the realistic reading of "re-check inside the transaction": the re-check is a `SELECT` and the write happens later in the same `READ COMMITTED` transaction, so a change can commit in between. Row 3 — where the re-check and the write are one atomic step — holds, which locates precisely what `FOR SHARE` buys: not the check, but its *atomicity with the write*.

**3. The trap: a fix that closes one property and silently leaves the other open.** Row 5 is re-check plus `FOR SHARE`. S4 holds. S9 is still violated, and the counterexample is three steps long:

```
t=1  re-check passes
t=2  clock reaches expiry
t=2  write lands  ->  effect committed at t = Expiry
```

**`FOR SHARE` pins the approver rows. Nothing pins the clock.** This is the result worth carrying out of the exercise, because row 5 is exactly what a careful engineer would build after reading the two counterexamples, and it would leave half the defect in place while appearing to resolve both.

**4. The two properties need different mechanisms.**

- **Approver validity is mutable state.** A row lock can hold it still: re-read the counted approvers inside the transaction after the lock, `FOR SHARE`, and require they are still active.
- **Expiry is the clock.** It cannot be held still, so the predicate has to be *part of the writing statement* — a conditional insert, with zero rows inserted meaning rejection — because a single SQL statement evaluates its predicate and performs its write atomically, which is the property a preceding `SELECT` lacks.

With both, every interleaving the model explores satisfies both invariants (row 6).

## Scope and limits

- This is a model of **ordering**, deliberately abstract. It proves nothing about cryptography, and it is not a proof about any implementation: it says the *mechanism* is sufficient against the interleavings modelled, not that a given piece of code implements the mechanism.
- Bounded: 3 approvers, threshold 2, a 4-point clock, one in-flight request. It therefore cannot rule out defects that need two concurrent requests, more approvers, or a longer clock. Exhaustive within those bounds, nothing more.
- `AtomicRecheck = TRUE` is the *optimistic* reading of a database transaction and is included only to locate what atomicity contributes; the recommendation rests on the pessimistic reading, `AtomicRecheck = FALSE`.
- The abstraction assumes a deactivation, once committed, is visible to any later read. That is true for `READ COMMITTED`; a replica serving stale reads would reopen the window and is out of scope here.

## Reproducing

```sh
java -cp tla2tools.jar tlc2.TLC -config TW-full-fix-S4.cfg QAuthTxnWindow
```

Configurations `TW-asis-*`, `TW-forshare-only-*`, `TW-recheck-atomic-*`, `TW-recheck-nonatomic-*`, `TW-recheck-nonatomic-forshare-*`, `TW-full-fix-*`, each in an S4 and an S9 variant because TLC stops at the first violated invariant. Raw TLC output: `../security-innovation/RAW-EVIDENCE/txn-window/`.
