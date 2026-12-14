#!/usr/bin/env python3
"""R2 independent explicit-state checker for the QAuth state model.

Part 1 re-implements research/formal/QAuthState.tla (MCQAuthState instance)
action by action, so its state graph can be compared with TLC's recorded
run (144,896 distinct states, 795,649 generated, depth 13).

Part 2 (KeyProp=True) adds what the implementation actually does with issuer
key compromise:
  - every service instance (and the issuer) verifies against a LOCAL keyring
    snapshot, refreshed by Reload(i); a failed reload keeps the old ring
    (modelled as "Reload not taken": no fairness, safety only);
  - the attacker who holds a compromised issuer key can mint tokens (Forge);
  - KeyCheck = "local": the gate trusts the local ring only (current code);
    KeyCheck = "db": the atomic check_and_consume transaction also reads the
    authoritative key registry (proposed change).

Stdlib only. Deterministic BFS. Prints a JSON summary per configuration.
"""
import json
import sys
import time
from collections import deque

INSTANCES = ("i1", "i2")
NONCES = ("n1", "n2", "n3")
TOKENS = ("t1", "t2")
GRANTS = ("g1", "g2")
TOKGRANT = {"t1": "g1", "t2": "g2"}
MODES = ("full", "compact")


class Model:
    def __init__(self, atomic=True, check_key_on_hit=True, max_gen=2,
                 key_prop=False, key_check="local", forged_tokens=()):
        self.atomic = atomic
        self.ckh = check_key_on_hit
        self.max_gen = max_gen
        self.key_prop = key_prop
        self.key_check = key_check
        # Tokens only the attacker can mint (issuer key compromised).
        self.forged = tuple(forged_tokens)
        self.tokgrant = dict(TOKGRANT)
        for f in self.forged:
            self.tokgrant[f] = "g1"  # attacker names a live grant
        self.all_tokens = TOKENS + self.forged

    # State: dict-like tuple. Field order fixed.
    # (active, issued, used, cache, keyOk, gen, consumed, reused, pending,
    #  log, ring, issuerRing)
    def init(self):
        active = tuple(True for _ in GRANTS)
        cache = tuple(frozenset() for _ in INSTANCES)
        gen = tuple(0 for _ in GRANTS)
        consumed = tuple(frozenset() for _ in GRANTS)
        reused = tuple(False for _ in GRANTS)
        pending = tuple(() for _ in INSTANCES)
        ring = tuple(True for _ in INSTANCES) if self.key_prop else ()
        issuer_ring = True if self.key_prop else None
        return (active, frozenset(), frozenset(), cache, True, gen, consumed,
                reused, pending, (), ring, issuer_ring)

    @staticmethod
    def gi(g):
        return GRANTS.index(g)

    @staticmethod
    def ii(i):
        return INSTANCES.index(i)

    def key_view(self, s, i):
        """Key status the gate on instance i uses for token verification."""
        if not self.key_prop:
            return s[4]
        return s[10][self.ii(i)]

    def verified(self, s, t, i, mode):
        issued, cache = s[1], s[3]
        if t not in issued:
            return False
        kv = self.key_view(s, i)
        if mode == "full":
            return kv
        return t in cache[self.ii(i)] and (kv or not self.ckh)

    def db_key_ok(self, s):
        return s[4] if (self.key_prop and self.key_check == "db") else True

    def accept(self, s, t, n, i, mode):
        active = s[0]
        entry = (t, n, i, mode, active[self.gi(self.tokgrant[t])], s[4],
                 # stale: instance ring still good while registry says compromised
                 bool(self.key_prop and s[10][self.ii(i)] and not s[4]))
        return s[9] + (entry,)

    def successors(self, s):
        (active, issued, used, cache, key_ok, gen, consumed, reused, pending,
         log, ring, issuer_ring) = s
        out = []
        # Issue(t): honest issuer signs with a key it believes good.
        for t in TOKENS:
            signer_ok = issuer_ring if self.key_prop else key_ok
            if t not in issued and active[self.gi(self.tokgrant[t])] and signer_ok:
                out.append(("Issue", (active, issued | {t}, used, cache, key_ok,
                                      gen, consumed, reused, pending, log, ring,
                                      issuer_ring)))
        # Forge(t): attacker with the compromised key mints a token.
        for t in self.forged:
            if t not in issued and not key_ok:
                out.append(("Forge", (active, issued | {t}, used, cache, key_ok,
                                      gen, consumed, reused, pending, log, ring,
                                      issuer_ring)))
        for t in self.all_tokens:
            for n in NONCES:
                for i in INSTANCES:
                    ix = self.ii(i)
                    for m in MODES:
                        ok = (self.verified(s, t, i, m)
                              and active[self.gi(self.tokgrant[t])]
                              and n not in used)
                        if self.atomic:
                            if ok and self.db_key_ok(s):
                                c2 = list(cache)
                                c2[ix] = cache[ix] | {t}
                                out.append(("Request", (active, issued, used | {n},
                                            tuple(c2), key_ok, gen, consumed,
                                            reused, pending,
                                            self.accept(s, t, n, i, m), ring,
                                            issuer_ring)))
                        else:
                            if ok and pending[ix] == ():
                                p2 = list(pending)
                                p2[ix] = (t, n, m)
                                out.append(("CheckOnly", (active, issued, used,
                                            cache, key_ok, gen, consumed, reused,
                                            tuple(p2), log, ring, issuer_ring)))
        if not self.atomic:
            for i in INSTANCES:
                ix = self.ii(i)
                if pending[ix] != ():
                    t, n, m = pending[ix]
                    c2 = list(cache)
                    c2[ix] = cache[ix] | {t}
                    p2 = list(pending)
                    p2[ix] = ()
                    out.append(("Commit", (active, issued, used | {n}, tuple(c2),
                                key_ok, gen, consumed, reused, tuple(p2),
                                self.accept(s, t, n, i, m), ring, issuer_ring)))
        for g in GRANTS:
            gx = self.gi(g)
            a2 = list(active)
            a2[gx] = False
            out.append(("Logout", (tuple(a2), issued, used, cache, key_ok, gen,
                                   consumed, reused, pending, log, ring,
                                   issuer_ring)))
        for g in GRANTS:
            gx = self.gi(g)
            for k in range(self.max_gen + 1):
                # Refresh(g,k) is one action whose body is a disjunction;
                # TLC enumerates both disjuncts.
                if k == gen[gx] and active[gx] and k < self.max_gen:
                    g2 = list(gen)
                    g2[gx] = k + 1
                    c2 = list(consumed)
                    c2[gx] = consumed[gx] | {k}
                    out.append(("Refresh", (active, issued, used, cache, key_ok,
                                tuple(g2), tuple(c2), reused, pending, log,
                                ring, issuer_ring)))
                if k in consumed[gx]:
                    a2 = list(active)
                    a2[gx] = False
                    r2 = list(reused)
                    r2[gx] = True
                    out.append(("Refresh", (tuple(a2), issued, used, cache,
                                key_ok, gen, consumed, tuple(r2), pending, log,
                                ring, issuer_ring)))
        if key_ok:
            out.append(("Compromise", (active, issued, used, cache, False, gen,
                                       consumed, reused, pending, log, ring,
                                       issuer_ring)))
        if self.key_prop:
            # Successful reload copies the authoritative status (retirement is
            # sticky). A failed reload is "no step".
            for i in INSTANCES:
                ix = self.ii(i)
                if ring[ix] != key_ok:
                    r2 = list(ring)
                    r2[ix] = key_ok
                    out.append(("Reload", (active, issued, used, cache, key_ok,
                                gen, consumed, reused, pending, log, tuple(r2),
                                issuer_ring)))
            if issuer_ring != key_ok:
                out.append(("IssuerReload", (active, issued, used, cache, key_ok,
                            gen, consumed, reused, pending, log, ring, key_ok)))
        return out

    # ---------------- properties ----------------
    def invariants(self):
        def type_ok(s):
            return isinstance(s[4], bool)

        def nonce_single_use(s):
            ns = [e[1] for e in s[9]]
            return len(ns) == len(set(ns))

        def no_accept_revoked(s):
            return all(e[4] for e in s[9])

        def no_accept_after_compromise(s):
            return all(e[5] for e in s[9])

        def compact_needs_prior_full(s):
            log = s[9]
            for k, e in enumerate(log):
                if e[3] == "compact" and not any(
                        p[0] == e[0] and p[2] == e[2] and p[3] == "full"
                        for p in log[:k]):
                    return False
            return True

        def reuse_revokes(s):
            return all((not s[7][x]) or (not s[0][x]) for x in range(len(GRANTS)))

        def accept_after_compromise_only_while_stale(s):
            # S3w: if a request is accepted after compromise, the accepting
            # instance had not yet completed a reload since the compromise.
            return all(e[5] or e[6] for e in s[9])

        def no_forged_acceptance(s):
            return all(e[0] not in self.forged for e in s[9])

        return {
            "TypeOK": type_ok,
            "NonceSingleUse": nonce_single_use,
            "NoAcceptanceWhenRevoked": no_accept_revoked,
            "NoAcceptanceAfterCompromise": no_accept_after_compromise,
            "CompactNeedsPriorFull": compact_needs_prior_full,
            "ReuseRevokes": reuse_revokes,
            "AcceptAfterCompromiseOnlyWhileStale": accept_after_compromise_only_while_stale,
            "NoForgedAcceptance": no_forged_acceptance,
        }

    @staticmethod
    def revocation_permanent(s, s2):
        return all((s[0][x]) or (not s2[0][x]) for x in range(len(GRANTS)))


def check(model, inv_names, max_states=20_000_000):
    invs = model.invariants()
    init = model.init()
    seen = {init: None}  # state -> (parent, action)
    depth = {init: 1}
    q = deque([init])
    generated = 1
    max_depth = 1
    t0 = time.time()
    for name in inv_names:
        if not invs[name](init):
            return {"violation": name, "trace": [("Init", init)]}
    while q:
        s = q.popleft()
        for act, s2 in model.successors(s):
            generated += 1
            if not model.revocation_permanent(s, s2):
                return {"violation": "RevocationPermanent",
                        "trace": trace(seen, s) + [(act, s2)]}
            if s2 in seen:
                continue
            seen[s2] = (s, act)
            depth[s2] = depth[s] + 1
            max_depth = max(max_depth, depth[s2])
            for name in inv_names:
                if not invs[name](s2):
                    return {"violation": name, "distinct": len(seen),
                            "generated": generated,
                            "trace": trace(seen, s) + [(act, s2)]}
            q.append(s2)
            if len(seen) > max_states:
                return {"error": "state limit"}
    return {"violation": None, "distinct": len(seen), "generated": generated,
            "depth": max_depth, "seconds": round(time.time() - t0, 2)}


def trace(seen, s):
    out = []
    while s is not None:
        prev = seen[s]
        if prev is None:
            out.append(("Init", s))
            break
        out.append((prev[1], s))
        s = prev[0]
    return list(reversed(out))


def show(tr):
    lines = []
    for act, s in tr:
        lines.append(f"{act}: keyOk={s[4]} ring={s[10]} issuerRing={s[11]} "
                     f"active={s[0]} issued={sorted(s[1])} log={list(s[9])}")
    return lines


BASE = ["TypeOK", "NonceSingleUse", "NoAcceptanceWhenRevoked",
        "NoAcceptanceAfterCompromise", "CompactNeedsPriorFull", "ReuseRevokes"]

CONFIGS = {
    # Reproduction of the TLC configurations.
    "repro-safe": (dict(), BASE),
    "repro-control-nonatomic": (dict(atomic=False), BASE),
    "repro-control-nonatomic-replay": (dict(atomic=False), ["TypeOK", "NonceSingleUse"]),
    "repro-control-cache-ignores-key": (dict(check_key_on_hit=False), BASE),
    # Key propagation, current implementation: must violate S3.
    "kp-local-S3": (dict(key_prop=True, key_check="local", forged_tokens=("f1",)), BASE),
    # Current implementation, weaker property: acceptance after compromise only
    # on an instance that has not reloaded since (bounded by reload success).
    "kp-local-S3w": (dict(key_prop=True, key_check="local", forged_tokens=("f1",)),
                     [b for b in BASE if b != "NoAcceptanceAfterCompromise"]
                     + ["AcceptAfterCompromiseOnlyWhileStale"]),
    # Proposed: registry checked inside the atomic transaction.
    "kp-db-S3": (dict(key_prop=True, key_check="db", forged_tokens=("f1",)),
                 BASE + ["NoForgedAcceptance"]),
    # Negative control for the proposal: registry check but non-atomic gate.
    "kp-db-nonatomic": (dict(key_prop=True, key_check="db", atomic=False,
                             forged_tokens=("f1",)), BASE + ["NoForgedAcceptance"]),
    # Control: cache ignores key with db check still on: db check must save it.
    "kp-db-cache-ignores-key": (dict(key_prop=True, key_check="db",
                                     check_key_on_hit=False, forged_tokens=("f1",)),
                                BASE + ["NoForgedAcceptance"]),
}

if __name__ == "__main__":
    names = sys.argv[1:] or list(CONFIGS)
    for name in names:
        kw, invs = CONFIGS[name]
        r = check(Model(**kw), invs)
        if "trace" in r:
            r["trace_len"] = len(r["trace"])
            r["trace"] = show(r["trace"])
        r["config"] = name
        r["params"] = kw
        r["invariants"] = invs + ["RevocationPermanent(action)"]
        print(json.dumps(r), flush=True)
