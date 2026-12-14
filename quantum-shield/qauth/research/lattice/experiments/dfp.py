#!/usr/bin/env python3
"""Exact decryption-failure probability for Kyber-style parameters (R3, Session B).

The MLWE core-SVP estimate is only half of what pins a Kyber parameter set.
The other half is the decryption-failure probability (DFP): the Kyber spec
targets < 2^-128 with margin, because failures leak secret-key information
(spec section 5.5). A "security per byte" frontier that ignores the DFP will
happily propose larger noise and call it an improvement.

Decryption noise per coefficient (spec Algorithms 4-6):

    w = e^T r - s^T e1 - s^T cu + e2 + cv

with s, e, r ~ CBD(eta1), e1, e2 ~ CBD(eta2), and cu, cv the compression
errors of rounding to du and dv bits. Failure when |w| > q/4; the polynomial
has n coefficients, so delta = 1 - (1 - p)^n.

Distributions are convolved directly (never by FFT): all terms are
non-negative, so there is no cancellation and tail masses near 2^-170 stay
accurate in float64, whose smallest normal is about 2^-1022.

Validated against the published values in Kyber round-3 Table 1.
"""
import json
from math import log2

import numpy as np

Q = 3329
N = 256


class Dist:
    """A pmf on consecutive integers: probs[i] is P[X = lo + i]."""

    __slots__ = ("lo", "p")

    def __init__(self, lo, p):
        self.lo, self.p = lo, np.asarray(p, dtype=np.float64)

    @property
    def hi(self):
        return self.lo + len(self.p) - 1

    def trim(self, eps=1e-310):
        nz = np.nonzero(self.p > eps)[0]
        if len(nz) == 0:
            return self
        return Dist(self.lo + int(nz[0]), self.p[nz[0]:nz[-1] + 1])

    def __add__(self, other):
        return Dist(self.lo + other.lo, np.convolve(self.p, other.p)).trim()

    def scale_support(self):
        return np.arange(self.lo, self.hi + 1)


def cbd(eta):
    """Centred binomial: sum of eta bits minus sum of eta bits."""
    from math import comb
    size = 2 * eta + 1
    p = np.zeros(size)
    for a in range(eta + 1):
        for b in range(eta + 1):
            p[a - b + eta] += comb(eta, a) * comb(eta, b)
    return Dist(-eta, p / p.sum())


def compression_error(q, d):
    """Exact error distribution of Decompress(Compress(x,d)) - x, x uniform in Z_q."""
    x = np.arange(q)
    c = np.round(x * (2 ** d) / q).astype(np.int64) % (2 ** d)
    xp = np.round(c * q / (2 ** d)).astype(np.int64) % q
    err = (xp - x + q // 2) % q - q // 2
    lo, hi = int(err.min()), int(err.max())
    p = np.zeros(hi - lo + 1)
    for v in err:
        p[v - lo] += 1
    return Dist(lo, p / q)


def product(a: Dist, b: Dist) -> Dist:
    """Distribution of the product of two independent variables."""
    sa, sb = a.scale_support(), b.scale_support()
    prods = np.outer(sa, sb).ravel()
    probs = np.outer(a.p, b.p).ravel()
    lo, hi = int(prods.min()), int(prods.max())
    out = np.zeros(hi - lo + 1)
    np.add.at(out, prods - lo, probs)
    return Dist(lo, out).trim()


def conv_power(d: Dist, times: int) -> Dist:
    """Distribution of a sum of `times` iid copies, by binary exponentiation."""
    result = Dist(0, np.array([1.0]))
    base = d
    while times:
        if times & 1:
            result = result + base
        times >>= 1
        if times:
            base = base + base
    return result


def dfp(k, eta1, eta2, du, dv, q=Q, n=N) -> dict:
    cu = compression_error(q, du)
    cv = compression_error(q, dv)
    s1, s2 = cbd(eta1), cbd(eta2)
    terms = k * n
    w = conv_power(product(s1, s1), terms)        # e^T r
    w = w + conv_power(product(s1, s2), terms)    # s^T e1 (sign irrelevant: symmetric)
    w = w + conv_power(product(s1, cu), terms)    # s^T cu
    w = w + s2                                    # e2
    w = w + cv                                    # cv
    support = w.scale_support()
    thr = q / 4.0
    p_coeff = float(w.p[np.abs(support) > thr].sum())
    # 1-(1-p)^n underflows for p ~ 2^-150; use -expm1(n*log1p(-p)).
    from math import expm1, log1p
    delta = -expm1(n * log1p(-p_coeff)) if 0 < p_coeff < 1 else float(p_coeff)
    return {
        "k": k, "eta1": eta1, "eta2": eta2, "du": du, "dv": dv, "q": q,
        "p_coefficient": p_coeff,
        "delta": delta,
        "log2_delta": (log2(delta) if delta > 0 else float("-inf")),
        "noise_support": [int(w.lo), int(w.hi)],
    }


STANDARD = {
    "Kyber512 / ML-KEM-512": dict(k=2, eta1=3, eta2=2, du=10, dv=4, published_log2_delta=-139),
    "Kyber768 / ML-KEM-768": dict(k=3, eta1=2, eta2=2, du=10, dv=4, published_log2_delta=-164),
    "Kyber1024 / ML-KEM-1024": dict(k=4, eta1=2, eta2=2, du=11, dv=5, published_log2_delta=-174),
}

if __name__ == "__main__":
    out = []
    for name, p in STANDARD.items():
        pub = p.pop("published_log2_delta")
        r = dfp(**p)
        r["name"] = name
        r["published_log2_delta"] = pub
        r["difference_bits"] = round(r["log2_delta"] - pub, 2)
        out.append(r)
        print(f"{name:26s} computed 2^{r['log2_delta']:.1f}   published 2^{pub}   "
              f"diff {r['difference_bits']:+.2f} bits", flush=True)
    print(json.dumps(out, indent=1))
