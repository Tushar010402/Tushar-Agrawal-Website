---------------------------- MODULE QAuthKeyProp ----------------------------
(***************************************************************************)
(* QAuthState refined with how issuer-key compromise actually propagates. *)
(*                                                                         *)
(* QAuthState uses one global keyOk that every instance sees at once.      *)
(* The implementation verifies against a LOCAL keyring per process,        *)
(* refreshed by a periodic keystore reload; a failed reload keeps the old  *)
(* ring. Here:                                                             *)
(*   keyOk          authoritative registry status (migration 0010)         *)
(*   ring[i]        status in instance i's local keyring                   *)
(*   issuerRing     status in the issuer's local keyring                   *)
(*   Reload(i)      successful reload (a failed one is "no step")          *)
(*   Forge(t)       issuer-host compromise: the attacker holds the key and *)
(*                  the issuer DB role, so forged tokens are allowlisted   *)
(*                                                                         *)
(* KeyCheckDb = FALSE: the gate trusts the local ring (code before 0012).  *)
(* KeyCheckDb = TRUE : the atomic transaction also reads the registry      *)
(*                     (authorize_request_keyed, migration 0012).          *)
(***************************************************************************)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS Instances, Nonces, Tokens, Forged, Grants, TokGrant, MaxGen,
          Atomic, CheckKeyOnHit, KeyCheckDb

AllTokens == Tokens \cup Forged

VARIABLES active, issued, used, cache, keyOk, gen, consumed, reused, pending,
          log, ring, issuerRing

vars == <<active, issued, used, cache, keyOk, gen, consumed, reused, pending,
          log, ring, issuerRing>>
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
    /\ ring = [i \in Instances |-> TRUE]
    /\ issuerRing = TRUE

Issue(t) ==
    /\ t \in Tokens /\ t \notin issued /\ active[TokGrant[t]] /\ issuerRing
    /\ issued' = issued \cup {t}
    /\ UNCHANGED <<active, used, cache, keyOk, gen, consumed, reused, pending,
                   log, ring, issuerRing>>

Forge(t) ==
    /\ t \in Forged /\ t \notin issued /\ ~keyOk
    /\ issued' = issued \cup {t}
    /\ UNCHANGED <<active, used, cache, keyOk, gen, consumed, reused, pending,
                   log, ring, issuerRing>>

Verified(t, i, mode) ==
    /\ t \in issued
    /\ IF mode = "full" THEN ring[i]
       ELSE t \in cache[i] /\ (ring[i] \/ ~CheckKeyOnHit)

DbKeyOk == ~KeyCheckDb \/ keyOk

Accept(t, n, i, mode) ==
    log' = Append(log, [t |-> t, n |-> n, i |-> i, mode |-> mode,
                        grantActive |-> active[TokGrant[t]], keyGood |-> keyOk,
                        stale |-> ring[i] /\ ~keyOk])

Request(t, n, i, mode) ==
    /\ Atomic
    /\ Verified(t, i, mode) /\ DbKeyOk
    /\ active[TokGrant[t]] /\ n \notin used
    /\ used' = used \cup {n}
    /\ cache' = [cache EXCEPT ![i] = @ \cup {t}]
    /\ Accept(t, n, i, mode)
    /\ UNCHANGED <<active, issued, keyOk, gen, consumed, reused, pending, ring,
                   issuerRing>>

CheckOnly(t, n, i, mode) ==
    /\ ~Atomic /\ pending[i] = <<>>
    /\ Verified(t, i, mode)
    /\ active[TokGrant[t]] /\ n \notin used
    /\ pending' = [pending EXCEPT ![i] = <<t, n, mode>>]
    /\ UNCHANGED <<active, issued, used, cache, keyOk, gen, consumed, reused,
                   log, ring, issuerRing>>

Commit(i) ==
    /\ ~Atomic /\ pending[i] # <<>>
    /\ LET t == pending[i][1] n == pending[i][2] mode == pending[i][3] IN
        /\ used' = used \cup {n}
        /\ cache' = [cache EXCEPT ![i] = @ \cup {t}]
        /\ Accept(t, n, i, mode)
    /\ pending' = [pending EXCEPT ![i] = <<>>]
    /\ UNCHANGED <<active, issued, keyOk, gen, consumed, reused, ring, issuerRing>>

Logout(g) ==
    /\ active' = [active EXCEPT ![g] = FALSE]
    /\ UNCHANGED <<issued, used, cache, keyOk, gen, consumed, reused, pending,
                   log, ring, issuerRing>>

Refresh(g, k) ==
    /\ \/ /\ k = gen[g] /\ active[g] /\ k < MaxGen
          /\ gen' = [gen EXCEPT ![g] = k + 1]
          /\ consumed' = [consumed EXCEPT ![g] = @ \cup {k}]
          /\ UNCHANGED <<active, reused>>
       \/ /\ k \in consumed[g]
          /\ active' = [active EXCEPT ![g] = FALSE]
          /\ reused' = [reused EXCEPT ![g] = TRUE]
          /\ UNCHANGED <<gen, consumed>>
    /\ UNCHANGED <<issued, used, cache, keyOk, pending, log, ring, issuerRing>>

Compromise ==
    /\ keyOk /\ keyOk' = FALSE
    /\ UNCHANGED <<active, issued, used, cache, gen, consumed, reused, pending,
                   log, ring, issuerRing>>

Reload(i) ==
    /\ ring[i] # keyOk /\ ring' = [ring EXCEPT ![i] = keyOk]
    /\ UNCHANGED <<active, issued, used, cache, keyOk, gen, consumed, reused,
                   pending, log, issuerRing>>

IssuerReload ==
    /\ issuerRing # keyOk /\ issuerRing' = keyOk
    /\ UNCHANGED <<active, issued, used, cache, keyOk, gen, consumed, reused,
                   pending, log, ring>>

Next ==
    \/ \E t \in Tokens : Issue(t)
    \/ \E t \in Forged : Forge(t)
    \/ \E t \in AllTokens, n \in Nonces, i \in Instances, m \in Modes :
          Request(t, n, i, m) \/ CheckOnly(t, n, i, m)
    \/ \E i \in Instances : Commit(i) \/ Reload(i)
    \/ \E g \in Grants : Logout(g)
    \/ \E g \in Grants, k \in 0..MaxGen : Refresh(g, k)
    \/ Compromise
    \/ IssuerReload

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
TypeOK == keyOk \in BOOLEAN /\ issued \subseteq AllTokens /\ used \subseteq Nonces
NonceSingleUse == \A a, b \in 1..Len(log) : a # b => log[a].n # log[b].n
NoAcceptanceWhenRevoked == \A k \in 1..Len(log) : log[k].grantActive
NoAcceptanceAfterCompromise == \A k \in 1..Len(log) : log[k].keyGood
CompactNeedsPriorFull ==
    \A k \in 1..Len(log) : log[k].mode = "compact" =>
        \E j \in 1..(k - 1) : /\ log[j].t = log[k].t /\ log[j].i = log[k].i
                              /\ log[j].mode = "full"
ReuseRevokes == \A g \in Grants : reused[g] => ~active[g]
\* S3w: acceptance after compromise only on an instance not yet reloaded.
AcceptAfterCompromiseOnlyWhileStale ==
    \A k \in 1..Len(log) : log[k].keyGood \/ log[k].stale
NoForgedAcceptance == \A k \in 1..Len(log) : log[k].t \notin Forged
RevocationPermanent == [][\A g \in Grants : ~active[g] => ~active'[g]]_vars
=============================================================================
