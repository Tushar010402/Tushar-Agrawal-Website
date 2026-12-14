#!/usr/bin/env python3
"""Core-SVP estimator for (Module-)LWE and (Module-)SIS — R3 Session B.

Implements the standard "2016 estimate" primal uSVP attack and the GSA-based
SIS estimate, as used in the Kyber (FIPS 203) and Dilithium (FIPS 204)
specifications. Stdlib only, so every line can be audited and cross-checked
against the official lattice-estimator.

Conventions
-----------
delta(beta): root-Hermite factor of BKZ-beta, Chen's asymptotic
    delta = ( (pi*beta)^(1/beta) * beta / (2*pi*e) ) ^ ( 1 / (2*(beta-1)) )

Primal uSVP (LWE, normal form, secret and error both from the same width):
    lattice dimension d = m + n + 1, volume q^m, and BKZ-beta recovers the
    unique short vector when
        sigma * sqrt(beta)  <=  delta^(2*beta - d - 1) * q^(m/d)
    minimised over the number of samples m used.

SIS (short vector of Euclidean norm <= B in a q-ary lattice of height n):
    BKZ-beta reaches  min_m  delta^m * q^(n/m)  (optimal m = sqrt(n log q / log delta)),
    so the attack succeeds when that quantity is <= B.

Costs (core-SVP, one call to an SVP oracle in dimension beta):
    classical sieve  2^(0.292 beta)
    quantum sieve    2^(0.265 beta)
    "gate count"     2^(0.292 beta + 16.4)   (sieve with its polynomial overhead)

Limitations are listed in LATTICE-FOUNDATIONS.md: this is an asymptotic model,
it ignores the module structure (no known attack exploits it for these
parameters), it uses the ell_2 relaxation for the ell_infinity SIS bound of
ML-DSA, and it does not model dual/hybrid attacks.
"""
from math import log2, log, pi, e, sqrt

BETA_MIN, BETA_MAX = 50, 3000


def delta_bkz(beta: float) -> float:
    return ((pi * beta) ** (1.0 / beta) * beta / (2 * pi * e)) ** (1.0 / (2.0 * (beta - 1)))


def log2_delta(beta: float) -> float:
    return log2(delta_bkz(beta))


def primal_usvp(n: int, q: int, sigma: float, m_max: int):
    """Smallest BKZ block size that solves the LWE instance, and the optimal m."""
    lq = log2(q)
    best = None
    for beta in range(BETA_MIN, BETA_MAX):
        ld = log2_delta(beta)
        lhs = log2(sigma) + 0.5 * log2(beta)
        # minimise over the number of samples actually used
        for m in range(max(1, n // 2), m_max + 1):
            d = m + n + 1
            rhs = (2 * beta - d - 1) * ld + (m / d) * lq
            if lhs <= rhs:
                best = (beta, m, d)
                break
        if best:
            return best
    return None


def sis_beta(n: int, q: int, bound_l2: float, m_max: int):
    """Smallest BKZ block size reaching a vector of Euclidean norm <= bound_l2."""
    lq, lb = log2(q), log2(bound_l2)
    for beta in range(BETA_MIN, BETA_MAX):
        ld = log2_delta(beta)
        for m in range(n + 1, m_max + 1):
            if m * ld + (n / m) * lq <= lb:
                return (beta, m)
    return None


def costs(beta: int) -> dict:
    return {
        "beta": beta,
        "classical": round(0.292 * beta, 1),
        "quantum": round(0.265 * beta, 1),
        "gates": round(0.292 * beta + 16.4, 1),
    }


# ---------------------------------------------------------------- parameters
def binomial_sigma(eta: int) -> float:
    """Centered binomial CBD(eta) has variance eta/2."""
    return sqrt(eta / 2.0)


def uniform_sigma(eta: int) -> float:
    """Uniform on [-eta, eta] has variance eta(eta+1)/3."""
    return sqrt(eta * (eta + 1) / 3.0)


# Standardised sets. q, n (ring degree), k (module rank), secret/error width.
ML_KEM = {
    # FIPS 203. MLWE with rank k over Z_q[X]/(X^256+1), CBD(eta1) secret/error.
    "ML-KEM-512": dict(n=256, k=2, q=3329, eta=3, dist="cbd", du=10, dv=4),
    "ML-KEM-768": dict(n=256, k=3, q=3329, eta=2, dist="cbd", du=10, dv=4),
    "ML-KEM-1024": dict(n=256, k=4, q=3329, eta=2, dist="cbd", du=11, dv=5),
}

ML_DSA = {
    # FIPS 204. MLWE (key recovery) with uniform secret in [-eta,eta];
    # MSIS (forgery) with the spec's zeta bound.
    "ML-DSA-44": dict(n=256, k=4, l=4, q=8380417, eta=2, tau=39, gamma1=2**17,
                      gamma2=(8380417 - 1) // 88, omega=80, beta_c=78, sig=2420, pk=1312),
    "ML-DSA-65": dict(n=256, k=6, l=5, q=8380417, eta=4, tau=49, gamma1=2**19,
                      gamma2=(8380417 - 1) // 32, omega=55, beta_c=196, sig=3309, pk=1952),
    "ML-DSA-87": dict(n=256, k=8, l=7, q=8380417, eta=2, tau=60, gamma1=2**19,
                      gamma2=(8380417 - 1) // 32, omega=75, beta_c=120, sig=4627, pk=2592),
}


def kem_security(p: dict) -> dict:
    n_lwe = p["n"] * p["k"]
    sigma = binomial_sigma(p["eta"])
    beta, m, d = primal_usvp(n_lwe, p["q"], sigma, m_max=n_lwe)
    out = costs(beta)
    out.update(dict(lwe_dimension=n_lwe, samples=m, lattice_dim=d, sigma=round(sigma, 4)))
    return out


def dsa_security(p: dict) -> dict:
    n_lwe = p["n"] * p["l"]            # secret s1 (rank l), samples from k rows
    sigma = uniform_sigma(p["eta"])
    beta_w, m, d = primal_usvp(n_lwe, p["q"], sigma, m_max=p["n"] * p["k"])
    # MSIS forgery: height k*n, width (k+l)*n, ell_infinity bound zeta.
    zeta = max(2 * p["gamma2"] + 1 + 2 ** 19 * p["tau"], 4 * p["gamma2"] + 2)
    width = p["n"] * (p["k"] + p["l"])
    bound_l2 = zeta * sqrt(width)      # ell_2 relaxation (conservative)
    s = sis_beta(p["n"] * p["k"], p["q"], bound_l2, m_max=width)
    out = {"mlwe": costs(beta_w), "mlwe_dim": n_lwe, "sigma": round(sigma, 4)}
    out["msis"] = costs(s[0]) if s else None
    out["msis_zeta"] = zeta
    return out


if __name__ == "__main__":
    import json
    res = {"ml_kem": {}, "ml_dsa": {}}
    for name, p in ML_KEM.items():
        res["ml_kem"][name] = kem_security(p)
    for name, p in ML_DSA.items():
        res["ml_dsa"][name] = dsa_security(p)
    print(json.dumps(res, indent=2))
