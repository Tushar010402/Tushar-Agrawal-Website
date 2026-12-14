#!/usr/bin/env python3
"""DFP-constrained security/size frontier for Kyber-style parameters (R3, Session B).

Combines the two constraints a real parameter set must satisfy:
  1. MLWE core-SVP hardness  (coresvp.py, validated against both specs)
  2. decryption-failure probability < 2^-128 with margin (dfp.py, validated
     to within 5 bits of the three published values, in the optimistic
     direction, so a safety margin is applied)

and asks whether the standardised ML-KEM sets are Pareto-optimal on
(bytes transmitted, estimated security) once both constraints hold.
"""
import json
import sys

from coresvp import primal_usvp, costs, binomial_sigma
from dfp import dfp, Dist, cbd, compression_error, product, conv_power
import numpy as np

Q, N = 3329, 256
# dfp.py reproduces published values within 5 bits but errs optimistic, so a
# set is only accepted if its computed delta is below 2^-128 by this margin.
DFP_MARGIN_BITS = 8
DFP_LIMIT = -128 - DFP_MARGIN_BITS


def tail_sensitivity(k, eta1, eta2, du, dv):
    """How fast the decryption-noise tail decays per unit of threshold."""
    cu, cv = compression_error(Q, du), compression_error(Q, dv)
    s1, s2 = cbd(eta1), cbd(eta2)
    t = k * N
    w = conv_power(product(s1, s1), t) + conv_power(product(s1, s2), t) \
        + conv_power(product(s1, cu), t) + s2 + cv
    sup = w.scale_support()
    out = {}
    for thr in range(826, 840):
        p = float(w.p[np.abs(sup) > thr].sum())
        out[thr] = (np.log2(p) if p > 0 else None)
    return out


def sizes(k, du, dv):
    pk = k * N * 12 / 8 + 32
    ct = (du * k * N + dv * N) / 8
    return int(pk), int(ct)


STANDARD = {(2, 3, 2, 10, 4): "ML-KEM-512", (3, 2, 2, 10, 4): "ML-KEM-768",
            (4, 2, 2, 11, 5): "ML-KEM-1024"}


def frontier():
    rows = []
    for k in (2, 3, 4, 5):
        for eta1 in (2, 3, 4, 5):
            for eta2 in (2, 3):
                for du in (9, 10, 11, 12):
                    for dv in (3, 4, 5, 6):
                        r = dfp(k, eta1, eta2, du, dv)
                        beta, m, d = primal_usvp(N * k, Q, binomial_sigma(eta1), N * k)
                        pk, ct = sizes(k, du, dv)
                        c = costs(beta)
                        rows.append(dict(
                            k=k, eta1=eta1, eta2=eta2, du=du, dv=dv,
                            classical=c["classical"], quantum=c["quantum"], beta=beta,
                            log2_delta=round(r["log2_delta"], 1),
                            pk_bytes=pk, ct_bytes=ct, total_bytes=pk + ct,
                            feasible=r["log2_delta"] <= DFP_LIMIT,
                            standard=STANDARD.get((k, eta1, eta2, du, dv))))
    return rows


def pareto(rows):
    f = [r for r in rows if r["feasible"]]
    front = []
    for r in f:
        if not any(o["total_bytes"] <= r["total_bytes"] and o["classical"] >= r["classical"]
                   and (o["total_bytes"], -o["classical"]) != (r["total_bytes"], -r["classical"])
                   for o in f):
            front.append(r)
    return sorted(front, key=lambda r: r["total_bytes"])


if __name__ == "__main__":
    print("# tail sensitivity of the decryption-noise threshold (ML-KEM-768)")
    for thr, lg in tail_sensitivity(3, 2, 2, 10, 4).items():
        print(f"  |w| > {thr}: log2 p = {lg:.2f}")
    rows = frontier()
    front = pareto(rows)
    out = {"dfp_limit_log2": DFP_LIMIT, "rows": rows, "pareto": front}
    json.dump(out, open(sys.argv[1], "w"), indent=1)
    print(f"\n# {len(rows)} candidates, {sum(r['feasible'] for r in rows)} feasible, "
          f"{len(front)} on the frontier")
    print("# Pareto frontier (feasible only)")
    for r in front:
        print(f"  k={r['k']} eta1={r['eta1']} eta2={r['eta2']} du={r['du']} dv={r['dv']}  "
              f"bytes={r['total_bytes']:5d} bits={r['classical']:6.1f} "
              f"log2delta={r['log2_delta']:7.1f} {r['standard'] or ''}")
    print("\n# the standardised sets")
    for r in rows:
        if r["standard"]:
            dom = [o for o in rows if o["feasible"] and o["total_bytes"] <= r["total_bytes"]
                   and o["classical"] > r["classical"]]
            print(f"  {r['standard']:12s} bytes={r['total_bytes']:5d} bits={r['classical']:6.1f} "
                  f"log2delta={r['log2_delta']:7.1f} feasible={r['feasible']} "
                  f"dominated_by={len(dom)}")
            for o in sorted(dom, key=lambda x: -x["classical"])[:3]:
                print(f"       k={o['k']} eta1={o['eta1']} eta2={o['eta2']} du={o['du']} "
                      f"dv={o['dv']} bytes={o['total_bytes']} bits={o['classical']} "
                      f"log2delta={o['log2_delta']}")
