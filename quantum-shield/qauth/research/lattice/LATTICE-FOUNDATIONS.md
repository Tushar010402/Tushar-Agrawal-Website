# Lattice parameter study (R3, Session B)

**Question the owner asked:** can changing the mathematical dimensions of our post-quantum primitives make them stronger or more efficient?

**Short answer, with numbers below:** not by tuning dimensions. The split between polynomial degree and module rank **does not move the estimate at all**; the modulus, not the dimension, is the dominant lever; and once the decryption-failure constraint is enforced, the standardised ML-KEM sets are the minimum-size choice everywhere in the 512-candidate grid searched here. Every number below is the output of a **cost model**, not a security guarantee — see §0. The useful finding is *where the levers actually are*, and a measured verification result (`VERIFICATION-AMORTISATION.md`) that bears on an open provider decision.

Everything here uses published parameters and public synthetic instances. Nothing targets a real key or system.

## 0. What these numbers are, and are not

Read this before any table below.

- **"Bits" here means core-SVP cost-model output, not proven security.** The core-SVP ("2016 estimate") methodology deliberately counts the cost of a *single* SVP call in dimension β and ignores everything else: the polynomially many SVP calls BKZ actually makes, the memory and communication cost of sieving (which push real attacks *harder*), and improvements such as dimensions-for-free and better sieves (which push them *easier*). It is a deliberately conservative yardstick for **comparing** parameter sets, which is exactly what this study does with it. It is not a lower bound on the work an attacker must do.
- **Reproducing the published tables validates my implementation, not the model.** §1 shows my estimator agreeing with Kyber's and Dilithium's published figures within one bit. That demonstrates I implemented the same model they did. It says nothing about whether the model is correct; if the model is wrong, I reproduce the error faithfully.
- **"Best known attacks" is a statement about the state of cryptanalysis**, which can change. Nothing here is a theorem about hardness.
- **No result here is evidence about breaking anything.** The empirical work in §4 is on toy lattices far below any standardised parameter set.

## 1. The estimator, and its validation

`experiments/coresvp.py` implements the primal uSVP "2016 estimate" and the BKZ root-Hermite model used by the Kyber and Dilithium specifications. It is stdlib-only so each line can be audited:

    delta(beta) = ((pi*beta)^(1/beta) * beta / (2*pi*e))^(1/(2*(beta-1)))
    success when   sigma*sqrt(beta) <= delta^(2*beta-d-1) * q^(m/d),   d = m+n+1
    cost: classical 2^(0.292*beta), quantum 2^(0.265*beta)

**Validation against the published tables** (this is the gate; an estimator that cannot reproduce them is not evidence of anything):

| Set | Published β | Mine | Published classical | Mine | Published dim d | Mine |
|---|---|---|---|---|---|---|
| Kyber512 | 403 | 406 | 118 | 118.6 | 1003 | 999 |
| Kyber768 | 625 | 624 | 182 | 182.2 | 1424 | 1427 |
| Kyber1024 | 877 | 874 | 256 | 255.2 | 1885 | 1867 |
| Dilithium2 MLWE (GSA) | 423 | 424 | 123 | 123.8 | — | — |
| Dilithium3 MLWE (GSA) | 624 | 624 | 182 | 182.2 | — | — |
| Dilithium5 MLWE (GSA) | 863 | 863 | 252 | 252.0 | — | — |

Sources: Kyber round-3 specification Table 4; Dilithium round-3 specification, "LWE Hardness (Core-SVP and refined)", the GSA row. Every value agrees within one bit, and two of the three Dilithium block sizes agree exactly.

**Deliberately not reimplemented:** the MSIS/forgery side of ML-DSA. Dilithium Appendix C.3 estimates an ℓ∞-norm SIS instance with a zone-based probabilistic model (q-vectors make the ℓ2 relaxation useless: a naive ℓ2 bound makes the problem look trivially easy, which an early version of this estimator duly reported). Published SIS numbers are used where the SIS side matters, and sweeps that would change the SIS instance hold γ1, γ2 and τ fixed.

## 2. Dimension allocation does not move the estimate (E2)

Fixing the total lattice dimension and splitting it differently between ring degree and module rank:

| Total dimension | degree × rank | β | classical bits |
|---|---|---|---|
| 1024 | 64 × 16 | 874 | 255.2 |
| 1024 | 128 × 8 | 874 | 255.2 |
| 1024 | 256 × 4 | 874 | 255.2 |
| 1024 | 512 × 2 | 874 | 255.2 |
| 1024 | 1024 × 1 | 874 | 255.2 |
| 1536 | any split | 1388 | 405.3 |

Identical, by construction: the best known attacks flatten the module to a plain lattice of dimension degree×rank, so the estimator cannot see the split. The Dilithium spec says the same in prose ("we do not currently have any way of exploiting this ring structure").

**Consequence.** Choosing degree 256 with rank k, rather than one big ring, is an *engineering* decision — NTT friendliness, code reuse across security levels, granularity of scaling. Raising the degree at fixed total dimension buys exactly zero estimated bits. This is the first thing to tell anyone who proposes "higher dimensions" as a security improvement.

Note the precise claim: the *estimate* is invariant, because the model flattens the module before it computes anything. That is weaker than "the security is identical". Two parameter sets the model cannot distinguish could still differ under an attack that exploits ring structure — none is known, which is why the model ignores it.

**Caveat that matters.** This is a statement about *best known attacks*. Structured lattices carry an assumption that their extra algebraic structure is not exploitable; if that ever breaks, the unstructured split is the safer one, and this table would stop being flat. The flatness is evidence about the state of cryptanalysis, not a theorem.

## 3. Security per dimension depends on the modulus (E3, E4)

Each extra 256 dimensions at ring degree 256:

| Family | q | bits added per +256 dimensions |
|---|---|---|
| Kyber-like, η=2 | 3329 | 66.8 → 77.4 (rising with k) |
| Dilithium-like, η=4 | 8380417 | 38.5 → 48.8 |

The same dimension increment is worth roughly **1.6× more** at Kyber's small modulus than at Dilithium's large one. Sweeping the modulus directly at fixed dimension 768 and η=2:

| log2 q | β | classical bits | pk bytes | bits per pk byte |
|---|---|---|---|---|
| 9 | 814 | 237.7 | 896 | 0.265 |
| 11 | 666 | 194.5 | 1088 | 0.179 |
| 13 | 556 | 162.4 | 1280 | 0.127 |
| 17 | 404 | 118.0 | 1664 | 0.071 |
| 23 | 271 | 79.1 | 2240 | 0.035 |
| 31 | 173 | 50.5 | 3008 | 0.017 |

**The modulus is the dominant lever, and it moves both axes the same way.** Going from log q = 23 to log q = 9 at fixed dimension *triples* estimated security and *shrinks* the public key by 60%: a 15× improvement in bits per byte. Dimension cannot do this — it buys security only by paying size.

This is why Kyber chose q = 3329 and why the practical floor is set elsewhere: q cannot shrink freely because the decryption-noise budget (section 5) and NTT-friendliness (q ≡ 1 mod 2n) constrain it. The lever is real but already pulled.

Noise is a weak lever by comparison (E5, dimension 768, q = 3329): η from 1 to 8 moves 165.6 → 222.2 bits, with the increments shrinking (η 1→2 gives +16.6 bits, η 4→8 gives +21.3 for four times the width), and every increase costs decryption-failure margin.

## 4. The asymptotic BKZ model, measured (E7)

`experiments/bkz_empirical.py` runs fplll's BKZ on random q-ary lattices and compares the root-Hermite factor actually achieved with δ(β). Medians over 5 instances at every point, four dimensions, block sizes 10–60 (220 records):

| β | δ measured (dim 90 / 120 / 150 / 180) | δ predicted | ratio range |
|---|---|---|---|
| 10 | 1.01661 / 1.01688 / 1.01779 / 1.01894 | 0.98947 | 1.027–1.030 |
| 20 | 1.01385 / 1.01395 / 1.01530 / 1.01659 | 1.00965 | 1.004–1.007 |
| 30 | 1.01223 / 1.01167 / 1.01266 / 1.01370 | 1.01240 | 0.999–1.001 |
| 40 | 1.01098 / 1.01105 / 1.01189 / 1.01289 | 1.01254 | 0.998–1.000 |
| 50 | 1.01066 / 1.01019 / 1.01106 / 1.01163 | 1.01206 | 0.998–1.000 |
| 60 | 1.01016 / 1.00928 / 1.00988 / 1.01067 | 1.01145 | 0.998–0.999 |

Three things are visible.

First, **the formula badly underpredicts δ at small β**: at β = 10 it returns 0.98947 while measurement gives 1.0166–1.0189, a ratio of 1.027–1.030. It is also non-monotonic from β = 10 to β = 40, predicting a *larger* δ at β = 40 than at β = 20, which is not how BKZ behaves. It is an asymptotic and must not be evaluated in that range; the estimator therefore starts its search at β = 50.

> **Correction (an earlier version of this document was wrong here).** That version argued the formula was "impossible" below β ≈ 50 because it returns δ < 1, "which no lattice basis can achieve". **That reasoning is false, and it is false in a way that matters.** A root-Hermite factor below 1 simply means a vector shorter than vol(L)^(1/d), which many lattices have: `diag(1, 100)` in dimension 2 has λ₁ = 1 against vol^(1/2) = 10, so δ = 0.3162. Worse, δ < 1 is the normal case for *exactly the lattices this estimator is about* — the planted vector in the primal uSVP embedding has δ = 0.99971 (ML-KEM-512), 0.99992 (ML-KEM-768) and 0.99819 (ML-DSA-65 MLWE). Finding a vector with δ < 1 **is the attack**, not an impossibility. Even for random lattices the Gaussian heuristic gives λ₁ ≈ √(d/2πe)·vol^(1/d), which is below vol^(1/d) whenever d < 2πe ≈ 17.08, so δ < 1 is expected in low dimension. δ(β) < 1 for β < 12.80 is a direct consequence of that same √(β/2πe) factor in the formula — unremarkable, not absurd.
>
> The practical conclusion is unchanged: do not evaluate this formula below β ≈ 50, and the estimator does not. But the conclusion now rests on the measured 2.7–3.0% error and the non-monotonicity, which is what the experiment actually shows. The discarded argument was the more striking-sounding one, which is precisely why it needed checking.

Second, in the regime where it is meant to apply, measurement and prediction agree to within **0.2%** at every one of the four dimensions (β = 50: 0.9981–0.9996; β = 60: 0.9978–0.9992), with real BKZ very slightly *stronger* than predicted — the conservative direction for an attacker, the optimistic one for a defender.

Third, the agreement **improves with dimension** (dim 180 sits at 0.999–1.000 where dim 120 sits at 0.998), which is the right direction for an asymptotic but is four data points, not a trend worth extrapolating.

**Limit, stated plainly:** these are block sizes ≤ 60 in dimension ≤ 180. ML-KEM and ML-DSA need β ≈ 400–900. This experiment cannot validate the extrapolation into that range; it checks that the model is sound at the bottom edge of its domain and identifies where it is invalid. Solving toy instances is not evidence about standardised parameters.

## 5. The decryption-failure constraint, and the real frontier

A "security per byte" frontier built on the MLWE estimate alone is misleading: it happily proposes larger noise, because it cannot see that noise costs decryption-failure probability (DFP), and failures leak key information (Kyber spec §5.5). The first version of this study did exactly that and "beat" every standardised set — an artefact, not a result.

`experiments/dfp.py` computes the DFP exactly, by convolving the actual noise distributions

    w = e^T r − s^T e1 − s^T cu + e2 + cv,   failure when |w| > q/4

with direct (never FFT) convolution, so that non-negative terms never cancel and tail masses near 2^-170 survive in float64.

**Validation:**

| Set | computed | published | difference |
|---|---|---|---|
| Kyber512 | 2^-142.0 | 2^-139 | −2.96 bits |
| Kyber768 | 2^-168.7 | 2^-164 | −4.70 bits |
| Kyber1024 | 2^-177.1 | 2^-174 | −3.07 bits |

Within 3–4.7 bits of the published values and consistently *optimistic*, so the model is used as a relative constraint with an 8-bit safety margin, never as an absolute certification. The threshold choice does not explain the gap: the noise tail decays only 0.45 bits per unit of threshold, so the difference is a genuine model difference from the official script, not an off-by-one.

**The constrained frontier.** 512 candidates (k ∈ 2..5, η1 ∈ 2..5, η2 ∈ 2..3, du ∈ 9..12, dv ∈ 3..6), each scored on MLWE bits, total transmitted bytes (pk + ct) and DFP:

- Under a plain δ < 2^-128 rule, one candidate appears to beat ML-KEM-1024: `du = 10` instead of 11 saves **128 ciphertext bytes at identical 255.2-bit security**, with δ = 2^-145.3.
- But the Kyber designers state a stricter target for levels 3 and 5: "decryption failure for our level 3 and 5 parameter sets is less than 2^-160". Applying *their* rule, that candidate is out.
- Under δ ≤ 2^-160, **ML-KEM-768 and ML-KEM-1024 are the minimum-byte points of the 512-candidate grid** at their estimated security levels. ML-KEM-512 is on the frontier too.

| k = 4, ≥ 255 bits, δ ≤ 2^-160, sorted by bytes | bytes | bits | log2 δ |
|---|---|---|---|
| **du=11, dv=5 — ML-KEM-1024** | **3136** | 255.2 | −177.1 |
| du=11, dv=6 | 3168 | 255.2 | −187.8 |
| du=12, dv=4 | 3232 | 255.2 | −183.6 |

**Finding, stated at the strength the evidence supports.** No candidate *in this grid* dominates the standardised sets once the designers' own failure target is enforced. The grid is a rectangular sweep of k, η1, η2, du and dv around the standard sets at fixed n = 256 and q = 3329; it does not vary n or q, and it is a search, not a proof of optimality. Both axes are model outputs: estimated bits from §0's cost model and δ from a model validated to ±5 bits. What this rules out is the specific hope that an easy retune of these five parameters would give QAuth equal security in fewer bytes. The only "improvement" parameter tuning offers is a 128-byte ciphertext saving bought by relaxing the level-5 failure probability from 2^-160 to ~2^-145 — a trade the designers explicitly declined. We report it as a measured trade-off, not as an improvement, and we do not propose it for any product.

## 6. What this rules out, and where the remaining leverage is

Ruled out by measurement, not by opinion:

1. Raising the ring degree at fixed total dimension: **exactly zero** change in the estimate.
2. Adding dimension: raises the estimate, but costs size proportionally and is 1.6× less efficient at a large modulus.
3. Raising the noise: diminishing returns, and it spends the failure budget.
4. Retuning these five ML-KEM parameters for size at equal estimated security: nothing available in the searched grid under the designers' stated constraints.

Leverage that remains, in order of measured promise:

1. **Implementation-level verification cost**, where the measured spread between conformant providers is 1.65× — far larger than anything parameter tuning offers at fixed security. See `VERIFICATION-AMORTISATION.md`.
2. The modulus, which is already at its practical floor for these schemes — relevant only to someone designing a new scheme, which we are not.

## Reproducing

    python experiments/coresvp.py                    # validation table
    python experiments/sweeps.py                     # E2-E6 sweeps
    python experiments/dfp.py                        # DFP validation
    python experiments/frontier.py out.json          # constrained frontier
    python experiments/bkz_empirical.py out.jsonl 5  # needs fpylll

Raw outputs: `../security-innovation/RAW-EVIDENCE/lattice/`. Run on the isolated Linux research host (AMD EPYC 9355 container, 16 vCPU), Python 3.12, fpylll 0.6.4, NumPy 2.5.5. CPU only: the GPU was fully occupied by an unrelated workload throughout, and none of these experiments is GPU-shaped (the estimator sweeps are microseconds; the convolutions are kilobyte-sized; BKZ is sequential).
