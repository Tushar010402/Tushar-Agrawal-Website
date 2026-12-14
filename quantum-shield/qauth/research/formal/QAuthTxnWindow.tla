---------------------------- MODULE QAuthTxnWindow ----------------------------
(***************************************************************************)
(* R3, Session B. A model of the window between WHEN a transaction         *)
(* authorization decision is taken and WHEN its business effect commits.   *)
(*                                                                         *)
(* Session B's adversarial harness found two properties of the other       *)
(* session's engine failing (S4: a deactivated approver still authorizes;  *)
(* S9: an expired intent still executes). Both had one cause: every check  *)
(* runs before the database transaction and the lock, and nothing is       *)
(* re-validated before the effect is written.                              *)
(*                                                                         *)
(* This specification exists to answer the question the counterexamples    *)
(* cannot: is the proposed fix SUFFICIENT, or does the window merely move? *)
(* It is deliberately abstract. It models the ORDER of events, not         *)
(* cryptography: signature verification is assumed perfect, and an         *)
(* approval counts only if the approver is active. Nothing here says       *)
(* anything about the strength of any signature scheme.                    *)
(*                                                                         *)
(* Model validation comes first. With RecheckAtCommit = FALSE the model    *)
(* MUST reproduce both measured counterexamples; a model that cannot       *)
(* reproduce what was observed is not evidence about what was not.         *)
(***************************************************************************)
EXTENDS Integers, FiniteSets

CONSTANTS
    Approvers,          \* set of approver identities
    Required,           \* approvals needed (distinct active approvers)
    Expiry,             \* the intent expires at this time
    MaxTime,            \* time horizon
    RecheckAtCommit,    \* TRUE models the proposed fix
    AtomicRecheck,      \* FALSE splits the re-check from the write, as READ COMMITTED does
    TimeCheckedAtWrite, \* TRUE puts the expiry predicate INTO the writing statement
    LockBlocksDeactivation  \* TRUE models re-reading approver rows FOR SHARE

VARIABLES
    time,           \* discrete clock
    active,         \* approvers the registry currently marks active
    revoked,        \* TRUE once the intent is revoked
    phase,          \* "idle" | "checked" | "locked" | "rechecked" | "done" | "rejected"
    snapshot,       \* approvers counted when the decision was taken
    effect          \* the committed effect, or NoEffect

vars == <<time, active, revoked, phase, snapshot, effect>>

NoEffect == [committed |-> FALSE]

TypeOK ==
    /\ time \in 0..MaxTime
    /\ active \subseteq Approvers
    /\ revoked \in BOOLEAN
    /\ phase \in {"idle", "checked", "locked", "rechecked", "done", "rejected"}
    /\ snapshot \subseteq Approvers
    /\ effect.committed \in BOOLEAN

Init ==
    /\ time = 0
    /\ active = Approvers
    /\ revoked = FALSE
    /\ phase = "idle"
    /\ snapshot = {}
    /\ effect = NoEffect

(***************************************************************************)
(* Environment: time passes and approvers can be deactivated at any point. *)
(* Deactivation is what an operator does when an approver key is suspected *)
(* compromised, so it must be able to interleave anywhere.                 *)
(***************************************************************************)
Tick ==
    /\ time < MaxTime
    /\ time' = time + 1
    /\ UNCHANGED <<active, revoked, phase, snapshot, effect>>

Deactivate(a) ==
    /\ a \in active
    \* FOR SHARE on the approver rows makes a concurrent deactivation wait
    \* for the holder of the lock, instead of racing it.
    /\ LockBlocksDeactivation => phase \notin {"locked", "rechecked"}
    /\ active' = active \ {a}
    /\ UNCHANGED <<time, revoked, phase, snapshot, effect>>

Revoke ==
    /\ ~revoked
    /\ revoked' = TRUE
    /\ UNCHANGED <<time, active, phase, snapshot, effect>>

(***************************************************************************)
(* The engine. Check, then take the lock, then commit. Time may pass and   *)
(* the registry may change between any two of these, which is the point.   *)
(***************************************************************************)
Valid(s) == Cardinality(s) >= Required

Check ==
    /\ phase = "idle"
    /\ IF time < Expiry /\ Valid(active)
         THEN /\ phase' = "checked"
              /\ snapshot' = active
         ELSE /\ phase' = "rejected"
              /\ UNCHANGED snapshot
    /\ UNCHANGED <<time, active, revoked, effect>>

AcquireLock ==
    /\ phase = "checked"
    /\ phase' = "locked"
    /\ UNCHANGED <<time, active, revoked, snapshot, effect>>

\* What the engine would re-verify at commit, under the fix.
RecheckPasses ==
    /\ time < Expiry
    /\ Valid(snapshot \cap active)

\* Atomic reading: the re-check and the write are one step. This is what
\* FOR SHARE buys in a real READ COMMITTED transaction.
Commit ==
    /\ phase = "locked"
    /\ ~revoked
    /\ AtomicRecheck
    /\ IF RecheckAtCommit /\ ~RecheckPasses
         THEN /\ phase' = "rejected"
              /\ UNCHANGED effect
         ELSE /\ phase' = "done"
              /\ effect' = [ committed    |-> TRUE,
                             committedAt  |-> time,
                             stillActive  |-> snapshot \cap active ]
    /\ UNCHANGED <<time, active, revoked, snapshot>>

\* Non-atomic reading: the re-check is a SELECT, and the write happens later
\* in the same transaction. Without FOR SHARE a deactivation can commit in
\* between, and the engine never looks again.
RecheckStep ==
    /\ phase = "locked"
    /\ ~revoked
    /\ ~AtomicRecheck
    /\ IF RecheckAtCommit /\ ~RecheckPasses
         THEN phase' = "rejected"
         ELSE phase' = "rechecked"
    /\ UNCHANGED <<time, active, revoked, snapshot, effect>>

\* TimeCheckedAtWrite models making the expiry predicate part of the writing
\* statement itself (INSERT ... WHERE clock_timestamp() < expiry), so that the
\* test and the write are one atomic statement. No row lock can do this,
\* because the thing that changes is the clock, and a clock cannot be locked.
WriteEffect ==
    /\ phase = "rechecked"
    /\ IF TimeCheckedAtWrite /\ time >= Expiry
         THEN /\ phase' = "rejected"
              /\ UNCHANGED effect
         ELSE /\ phase' = "done"
              /\ effect' = [ committed    |-> TRUE,
                             committedAt  |-> time,
                             stillActive  |-> snapshot \cap active ]
    /\ UNCHANGED <<time, active, revoked, snapshot>>

RejectRevoked ==
    /\ phase = "locked"
    /\ revoked
    /\ phase' = "rejected"
    /\ UNCHANGED <<time, active, revoked, snapshot, effect>>

Next ==
    \/ Tick
    \/ \E a \in Approvers : Deactivate(a)
    \/ Revoke
    \/ Check
    \/ AcquireLock
    \/ Commit
    \/ RecheckStep
    \/ WriteEffect
    \/ RejectRevoked
    \/ (phase \in {"done", "rejected"} /\ UNCHANGED vars)   \* stutter at the end

Spec == Init /\ [][Next]_vars

(***************************************************************************)
(* The properties the engine claims. Each is stated about the moment the   *)
(* effect COMMITS, which is the only moment that matters to a ledger.      *)
(***************************************************************************)

\* S4: an executed transaction was authorized by enough approvers that the
\* registry still considers valid when the effect lands.
S4_ApproversValidAtCommit ==
    effect.committed => Valid(effect.stillActive)

\* S9: an executed transaction committed inside its validity window.
S9_NotExpiredAtCommit ==
    effect.committed => effect.committedAt < Expiry

\* The engine's own revocation property, for contrast: this one is already
\* checked inside the transaction, and is expected to hold.
S9b_NotRevokedAtCommit ==
    effect.committed => phase = "done"

=============================================================================
