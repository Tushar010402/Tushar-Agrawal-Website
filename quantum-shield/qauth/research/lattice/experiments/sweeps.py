#!/usr/bin/env python3
"""Lattice parameter sweeps for R3 Session B.

Uses the validated MLWE core-SVP estimator (coresvp.py) to answer, with
numbers rather than intuition:

  E2  At a fixed total lattice dimension, does splitting it differently
      between polynomial degree and module rank change estimated security?
  E3  How many bits does each extra unit of dimension buy?
  E4  How does the modulus trade against security and against size?
  E5  How sensitive is security to the secret/error width?
  E6  Security per byte: are the standardised sets on the Pareto frontier?

Only the MLWE (key-recovery) side is estimated. The MSIS/forgery side of
ML-DSA needs the ell_infinity analysis of Dilithium Appendix C.3, which this
estimator deliberately does not reimplement; sweeps that would change the
MSIS instance hold gamma1, gamma2 and tau fixed and are marked accordingly.
"""
import json
from math import log2, sqrt

from coresvp import primal_usvp, costs, binomial_sigma, uniform_sigma

Q_KYBER, Q_DILITHIUM = 3329, 8380417


def bits(n_lwe, q, sigma, m_max=None):
    r = primal_usvp(n_lwe, q, sigma, m_max or n_lwe)
    if not r:
        return None
    beta, m, d = r
    c = costs(beta)
    c.update(dict(samples=m, lattice_dim=d))
    return c


def e2_structure():
    """Constant total dimension, different (degree, rank) splits."""
    out = []
    for total in (1024, 1536):
        for n_poly in (64, 128, 256, 512, 1024):
            if total % n_poly:
                continue
            k = total // n_poly
            c = bits(total, Q_KYBER, binomial_sigma(2))
            out.append(dict(total_dim=total, degree=n_poly, rank=k, **c))
    return out


def e3_dimension():
    """Rank sweep at degree 256 (the ML-KEM/ML-DSA ring)."""
    out = []
    for q, sig, label in ((Q_KYBER, binomial_sigma(2), "kyber-like eta2"),
                          (Q_DILITHIUM, uniform_sigma(4), "dilithium-like eta4")):
        prev = None
        for k in range(1, 13):
            n = 256 * k
            c = bits(n, q, sig)
            step = None if prev is None else round(c["classical"] - prev, 2)
            prev = c["classical"]
            out.append(dict(family=label, q=q, rank=k, dim=n, bits_per_rank_step=step, **c))
    return out


def e4_modulus():
    """Modulus sweep at fixed dimension and noise."""
    out = []
    for n in (768, 1536):
        for log_q in range(9, 32, 2):
            q = (1 << log_q) + 1
            c = bits(n, q, binomial_sigma(2))
            # public-key bytes for an MLWE key: n * ceil(log2 q) bits + seed
            pk = n * log_q / 8 + 32
            out.append(dict(dim=n, log2_q=log_q, pk_bytes=round(pk),
                            bits_per_pk_byte=round(c["classical"] / pk, 4), **c))
    return out


def e5_noise():
    """Secret/error width sweep (centred binomial and uniform)."""
    out = []
    for n, q in ((768, Q_KYBER), (1280, Q_DILITHIUM)):
        for eta in range(1, 9):
            for dist, s in (("cbd", binomial_sigma(eta)), ("uniform", uniform_sigma(eta))):
                c = bits(n, q, s)
                out.append(dict(dim=n, q=q, eta=eta, dist=dist, sigma=round(s, 4), **c))
    return out


def e6_frontier():
    """Security per byte for ML-KEM-like KEM parameters.

    pk = k*256*12/8 + 32 bytes; ct = (du*k*256 + dv*256)/8 bytes.
    Standardised sets are flagged so the frontier can be read against them.
    """
    std = {(2, 3, 10, 4): "ML-KEM-512", (3, 2, 10, 4): "ML-KEM-768",
           (4, 2, 11, 5): "ML-KEM-1024"}
    out = []
    for k in range(2, 7):
        for eta in (2, 3, 4):
            for du, dv in ((10, 4), (11, 5), (12, 5)):
                n = 256 * k
                sigma = binomial_sigma(eta)
                c = bits(n, Q_KYBER, sigma)
                pk = k * 256 * 12 / 8 + 32
                ct = (du * k * 256 + dv * 256) / 8
                out.append(dict(rank=k, eta=eta, du=du, dv=dv, pk_bytes=int(pk),
                                ct_bytes=int(ct), total_bytes=int(pk + ct),
                                standard=std.get((k, eta, du, dv)),
                                bits_per_byte=round(c["classical"] / (pk + ct), 4), **c))
    return out


def pareto(rows, cost_key, value_key):
    """Rows not dominated on (lower cost, higher value)."""
    front = []
    for r in rows:
        if not any(o[cost_key] <= r[cost_key] and o[value_key] >= r[value_key]
                   and (o[cost_key], -o[value_key]) != (r[cost_key], -r[value_key])
                   for o in rows):
            front.append(r)
    return sorted(front, key=lambda r: r[cost_key])


if __name__ == "__main__":
    res = {
        "E2_structure_at_fixed_dimension": e2_structure(),
        "E3_dimension_scaling": e3_dimension(),
        "E4_modulus": e4_modulus(),
        "E5_noise": e5_noise(),
        "E6_kem_frontier": e6_frontier(),
    }
    res["E6_pareto"] = pareto(res["E6_kem_frontier"], "total_bytes", "classical")
    print(json.dumps(res, indent=1))
