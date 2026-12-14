---------------------------- MODULE QAuthState ----------------------------
(***************************************************************************)
(* Abstract model of QAuth v3 authoritative state transitions:             *)
(*   - resource authorization with single-use proof nonces shared by every *)
(*     service instance (PostgreSQL qauth_security.check_and_consume);     *)
(*   - grant revocation (logout, refresh-secret reuse, withdrawal);        *)
(*   - refresh-secret rotation with reuse detection;                       *)
(*   - per-instance verification caches (experimental compact              *)
(*     presentation) and issuer-key compromise.                            *)
(*                                                                         *)
(* Cryptography is abstracted: a request either carries a valid proof by   *)
(* the bound client (Valid = TRUE) or it does not. The model checks the    *)
(* state machine, not the signature schemes.                               *)
(*                                                                         *)
(* Two switches give negative controls that must FAIL:                     *)
(*   Atomic = FALSE        : check and nonce reservation as two steps;     *)
(*   CheckKeyOnHit = FALSE : cached verifications ignore key compromise.   *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS Instances, Nonces, Tokens, Grants, TokGrant, MaxGen, Atomic, CheckKeyOnHit

VARIABLES
    active,     \* [Grants -> BOOLEAN]  grant not revoked
    issued,     \* SUBSET Tokens        access tokens signed while the key was good
    used,       \* SUBSET Nonces        consumed proof nonces (shared database)
    cache,      \* [Instances -> SUBSET Tokens] cached full verifications
    keyOk,      \* BOOLEAN              issuer key not retired as compromised
    gen,        \* [Grants -> Nat]      current refresh-secret generation
    consumed,   \* [Grants -> SUBSET Nat] rotated (spent) refresh generations
    reused,     \* [Grants -> BOOLEAN]  a spent refresh secret was presented
    pending,    \* [Instances -> Seq]   in-progress non-atomic checks only
    log         \* Seq of accepted resource requests (history variable)

vars == <<active, issued, used, cache, keyOk, gen, consumed, reused, pending, log>>
Modes == {"full", "compact"}

Init ==
    /\ active = [g \in Grants |-> TRUE]
    /\ issued = {}
    /\ used = {}
    /\ cache = [i \in Instances |-> {}]
    /\ keyOk = TRUE
    /\ gen = [g \in Grants |-> 0]
    /\ consumed = [g \in Grants |-> {}]
    /\ reused = [g \in Grants |-> FALSE]
    /\ pending = [i \in Instances |-> <<>>]
    /\ log = <<>>

\* The issuer signs an access token for an active grant with a good key.
Issue(t) ==
    /\ t \notin issued /\ active[TokGrant[t]] /\ keyOk
    /\ issued' = issued \cup {t}
    /\ UNCHANGED <<active, used, cache, keyOk, gen, consumed, reused, pending, log>>

\* Token verification part of the gate: full = verify signatures now with the
\* live keyring; compact = a cached full verification on this instance, plus
\* the live key-window check when CheckKeyOnHit.
Verified(t, i, mode) ==
    /\ t \in issued
    /\ IF mode = "full" THEN keyOk
       ELSE t \in cache[i] /\ (keyOk \/ ~CheckKeyOnHit)

Accept(t, n, i, mode) ==
    log' = Append(log, [t |-> t, n |-> n, i |-> i, mode |-> mode,
                        grantActive |-> active[TokGrant[t]], keyGood |-> keyOk])

\* Atomic gate: revocation check and nonce reservation in one transaction.
Request(t, n, i, mode, valid) ==
    /\ Atomic
    /\ valid /\ Verified(t, i, mode)
    /\ active[TokGrant[t]] /\ n \notin used
    /\ used' = used \cup {n}
    /\ cache' = [cache EXCEPT ![i] = @ \cup {t}]
    /\ Accept(t, n, i, mode)
    /\ UNCHANGED <<active, issued, keyOk, gen, consumed, reused, pending>>

\* Negative control: read (check) and write (reserve) in separate steps.
CheckOnly(t, n, i, mode, valid) ==
    /\ ~Atomic /\ pending[i] = <<>>
    /\ valid /\ Verified(t, i, mode)
    /\ active[TokGrant[t]] /\ n \notin used
    /\ pending' = [pending EXCEPT ![i] = <<t, n, mode>>]
    /\ UNCHANGED <<active, issued, used, cache, keyOk, gen, consumed, reused, log>>

Commit(i) ==
    /\ ~Atomic /\ pending[i] # <<>>
    /\ LET t == pending[i][1] n == pending[i][2] mode == pending[i][3] IN
        /\ used' = used \cup {n}
        /\ cache' = [cache EXCEPT ![i] = @ \cup {t}]
        /\ Accept(t, n, i, mode)
    /\ pending' = [pending EXCEPT ![i] = <<>>]
    /\ UNCHANGED <<active, issued, keyOk, gen, consumed, reused>>

\* Requests without a valid proof (stolen token, forged or tampered proof)
\* never satisfy the gate and never change state, so no action models them:
\* every log entry below comes from Request/Commit, which require valid.

Logout(g) ==
    /\ active' = [active EXCEPT ![g] = FALSE]
    /\ UNCHANGED <<issued, used, cache, keyOk, gen, consumed, reused, pending, log>>

\* Present refresh generation k: the current one rotates; a spent one is
\* reuse and revokes the whole grant; anything else is refused.
Refresh(g, k) ==
    /\ \/ /\ k = gen[g] /\ active[g] /\ k < MaxGen
          /\ gen' = [gen EXCEPT ![g] = k + 1]
          /\ consumed' = [consumed EXCEPT ![g] = @ \cup {k}]
          /\ UNCHANGED <<active, reused>>
       \/ /\ k \in consumed[g]
          /\ active' = [active EXCEPT ![g] = FALSE]
          /\ reused' = [reused EXCEPT ![g] = TRUE]
          /\ UNCHANGED <<gen, consumed>>
    /\ UNCHANGED <<issued, used, cache, keyOk, pending, log>>

Compromise ==
    /\ keyOk /\ keyOk' = FALSE
    /\ UNCHANGED <<active, issued, used, cache, gen, consumed, reused, pending, log>>

Next ==
    \/ \E t \in Tokens : Issue(t)
    \/ \E t \in Tokens, n \in Nonces, i \in Instances, m \in Modes :
          \/ Request(t, n, i, m, TRUE)
          \/ CheckOnly(t, n, i, m, TRUE)
    \/ \E i \in Instances : Commit(i)
    \/ \E g \in Grants : Logout(g)
    \/ \E g \in Grants, k \in 0..MaxGen : Refresh(g, k)
    \/ Compromise

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
TypeOK ==
    /\ active \in [Grants -> BOOLEAN]
    /\ issued \subseteq Tokens /\ used \subseteq Nonces
    /\ keyOk \in BOOLEAN

\* S1: a proof nonce is accepted at most once across all instances.
NonceSingleUse ==
    \A a, b \in 1..Len(log) : a # b => log[a].n # log[b].n

\* S2: no request is accepted while its grant is revoked.
NoAcceptanceWhenRevoked == \A k \in 1..Len(log) : log[k].grantActive

\* S3: no request is accepted after the issuer key is compromised, whether
\* presented in full or by cached reference.
NoAcceptanceAfterCompromise == \A k \in 1..Len(log) : log[k].keyGood

\* S4: a compact acceptance is preceded by a full acceptance of the same
\* token on the same instance.
CompactNeedsPriorFull ==
    \A k \in 1..Len(log) : log[k].mode = "compact" =>
        \E j \in 1..(k - 1) : /\ log[j].t = log[k].t /\ log[j].i = log[k].i
                              /\ log[j].mode = "full"

\* S5: refresh-secret reuse always leaves the grant revoked.
ReuseRevokes == \A g \in Grants : reused[g] => ~active[g]

\* S6 (action property): revocation is permanent.
RevocationPermanent == [][\A g \in Grants : ~active[g] => ~active'[g]]_vars
=============================================================================
