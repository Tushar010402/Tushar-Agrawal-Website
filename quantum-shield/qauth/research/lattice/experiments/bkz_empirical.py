#!/usr/bin/env python3
"""Empirical root-Hermite factor of BKZ on random q-ary lattices (R3, Session B).

The core-SVP estimator rests on one asymptotic assumption: BKZ with block size
beta reduces a lattice to root-Hermite factor
    delta(beta) = ((pi beta)^(1/beta) beta / (2 pi e))^(1/(2(beta-1))).
This experiment measures the delta actually achieved by fplll's BKZ on random
q-ary lattices (the shape LWE/SIS attacks face) for small, reachable block
sizes, and compares it with that formula.

Toy sizes only. Reaching a given delta on dimension 140 says nothing about
breaking ML-KEM or ML-DSA; it tests whether the *model* used to extrapolate is
accurate, and in which direction it errs.

Usage: python bkz_empirical.py OUT.jsonl [trials] [seed0]
"""
import json
import sys
import time
from math import exp, log, pi, e, sqrt

from fpylll import IntegerMatrix, LLL, BKZ, GSO, FPLLL


def delta_asymptotic(beta):
    if beta < 2:
        return None
    return ((pi * beta) ** (1.0 / beta) * beta / (2 * pi * e)) ** (1.0 / (2.0 * (beta - 1)))


def run(dim, bits, betas, trial, seed):
    """One random q-ary lattice: LLL, then progressive BKZ; record delta after each."""
    FPLLL.set_random_seed(seed)
    A = IntegerMatrix.random(dim, "qary", k=dim // 2, bits=bits)
    M = GSO.Mat(LLL.reduction(A))
    M.update_gso()
    # log2 volume: q-ary with k = dim/2 gives vol = q^(dim/2), q ~ 2^bits
    log2_vol_root = bits / 2.0           # log2( vol^(1/dim) )
    out = []

    def record(label, t):
        M.update_gso()
        b1 = sqrt(M.get_r(0, 0))
        d_emp = 2 ** ((log(b1, 2) - log2_vol_root) / dim)
        out.append(dict(dim=dim, bits=bits, trial=trial, seed=seed, step=label,
                        delta=d_emp, log2_b1=log(b1, 2), seconds=round(t, 2),
                        delta_asymptotic=delta_asymptotic(label if isinstance(label, int) else 2)))
        return d_emp

    t0 = time.time()
    record(2, time.time() - t0)          # LLL ~ "BKZ-2"
    for beta in betas:
        t0 = time.time()
        par = BKZ.Param(beta, strategies=BKZ.DEFAULT_STRATEGY,
                        flags=BKZ.AUTO_ABORT | BKZ.GH_BND, max_loops=8)
        BKZ.reduction(M.B, par)
        M = GSO.Mat(M.B)
        record(beta, time.time() - t0)
    return out


if __name__ == "__main__":
    out_path = sys.argv[1]
    trials = int(sys.argv[2]) if len(sys.argv) > 2 else 5
    seed0 = int(sys.argv[3]) if len(sys.argv) > 3 else 1000
    betas = [10, 20, 25, 30, 35, 40, 45, 50, 55, 60]
    with open(out_path, "w") as fh:
        for dim, bits in ((90, 20), (120, 20), (150, 20), (180, 24)):
            for t in range(trials):
                for rec in run(dim, bits, betas, t, seed0 + 1000 * dim + t):
                    fh.write(json.dumps(rec) + "\n")
                    fh.flush()
                print(f"dim {dim} trial {t} done", flush=True)
