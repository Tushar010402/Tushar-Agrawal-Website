//! Amortised ML-DSA-65 verification under a fixed issuer key (R3, Session B).
//!
//! QAuth's resource gate verifies many tokens signed by the SAME issuer key.
//! ML-DSA verification starts by expanding the matrix A from the 32-byte seed
//! rho with SHAKE-128 rejection sampling (k*l = 30 polynomials for ML-DSA-65)
//! and by moving t1 into the NTT domain. Both depend only on the public key,
//! so under a fixed key they can be computed once. The Dilithium specification
//! notes this explicitly ("If storage space is not a factor, then A-hat can be
//! pre-computed and be part of the secret/public key", round-3 spec, sec. 3.1).
//!
//! This binary measures what that is worth, and which providers allow it
//! through their public API:
//!
//!   pqclean-per-call    pqcrypto-mldsa: verify_detached_signature(sig, msg, pk)
//!                       takes the encoded key every time; no way to amortise.
//!   rustcrypto-decode   ml-dsa: VerifyingKey::decode(pk) inside the loop.
//!   rustcrypto-cached   ml-dsa: VerifyingKey::decode(pk) once, verify N times.
//!   libcrux-per-call    libcrux-ml-dsa: verify(key, ...) each time.
//!
//! Method (same as the R1/R2 benchmarks): interleaved rounds in a fresh random
//! order each round, per-round mean over a batch, report the median and IQR of
//! per-round values plus paired per-round ratios. Thread CPU time and wall
//! time are both recorded so a loaded machine is visible.

use std::time::Instant;

use ml_dsa::signature::{Keypair, Signer};
use ml_dsa::{
    EncodedSignature, EncodedVerifyingKey, MlDsa65, Signature, SigningKey, VerifyingKey,
};

const MSG: &[u8] = b"QAuth v3 research: synthetic token transcript for verification benchmarking";

fn thread_cpu_ns() -> u128 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: valid pointer to a timespec owned by this frame.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    assert_eq!(rc, 0);
    ts.tv_sec as u128 * 1_000_000_000 + ts.tv_nsec as u128
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[(((v.len() - 1) as f64) * p).round() as usize]
}

/// xorshift, so the ordering is reproducible without a dependency.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, (self.next() % (i as u64 + 1)) as usize);
        }
    }
}

fn main() {
    let args: Vec<usize> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let rounds = *args.first().unwrap_or(&60);
    let batch = *args.get(1).unwrap_or(&32);

    // One fixed issuer key and one signature, as a resource server sees them.
    let mut seed = ml_dsa::B32::default();
    seed.copy_from_slice(&[7u8; 32]);
    let sk: SigningKey<MlDsa65> = SigningKey::<MlDsa65>::from_seed(&seed);
    let vk_bytes = sk.verifying_key().encode().to_vec();
    let sig_bytes = sk.sign(MSG).encode().to_vec();

    // Provider-native decoded forms, prepared once.
    let enc_vk = EncodedVerifyingKey::<MlDsa65>::try_from(vk_bytes.as_slice()).unwrap();
    let vk_cached = VerifyingKey::<MlDsa65>::decode(&enc_vk);
    let enc_sig = EncodedSignature::<MlDsa65>::try_from(sig_bytes.as_slice()).unwrap();
    let sig_rc = Signature::<MlDsa65>::decode(&enc_sig).unwrap();

    let pq_pk = {
        use pqcrypto_traits::sign::PublicKey;
        pqcrypto_mldsa::mldsa65::PublicKey::from_bytes(&vk_bytes).unwrap()
    };
    // pqcrypto signs with its own key; verify its own signature for a fair loop.
    let (pq_pk2, pq_sk2) = pqcrypto_mldsa::mldsa65::keypair();
    let pq_sig = pqcrypto_mldsa::mldsa65::detached_sign(MSG, &pq_sk2);
    let _ = &pq_pk;

    let lc_vk = libcrux_ml_dsa::ml_dsa_65::MLDSA65VerificationKey::new(
        vk_bytes.as_slice().try_into().unwrap(),
    );
    let lc_sig = libcrux_ml_dsa::ml_dsa_65::MLDSA65Signature::new(
        sig_bytes.as_slice().try_into().unwrap(),
    );

    // Correctness gate: every variant must accept before anything is timed.
    assert!(vk_cached.verify_with_context(MSG, &[], &sig_rc), "rustcrypto cached");
    assert!(
        pqcrypto_mldsa::mldsa65::verify_detached_signature(&pq_sig, MSG, &pq_pk2).is_ok(),
        "pqclean"
    );
    assert!(
        libcrux_ml_dsa::ml_dsa_65::verify(&lc_vk, MSG, &[], &lc_sig).is_ok(),
        "libcrux"
    );

    let names = [
        "rustcrypto-cached",
        "rustcrypto-decode",
        "pqclean-per-call",
        "libcrux-per-call",
    ];
    let mut cpu: Vec<Vec<f64>> = vec![Vec::new(); names.len()];
    let mut wall: Vec<Vec<f64>> = vec![Vec::new(); names.len()];
    let mut rng = Rng(0x5eed_1234_abcd_ef01);

    for _ in 0..rounds {
        let mut order: Vec<usize> = (0..names.len()).collect();
        rng.shuffle(&mut order);
        for &i in &order {
            let c0 = thread_cpu_ns();
            let w0 = Instant::now();
            let mut acc = 0usize;
            for _ in 0..batch {
                acc += match i {
                    0 => vk_cached.verify_with_context(MSG, &[], &sig_rc) as usize,
                    1 => {
                        let vk = VerifyingKey::<MlDsa65>::decode(&enc_vk);
                        vk.verify_with_context(MSG, &[], &sig_rc) as usize
                    }
                    2 => pqcrypto_mldsa::mldsa65::verify_detached_signature(&pq_sig, MSG, &pq_pk2)
                        .is_ok() as usize,
                    _ => libcrux_ml_dsa::ml_dsa_65::verify(&lc_vk, MSG, &[], &lc_sig).is_ok()
                        as usize,
                };
            }
            let w = w0.elapsed().as_nanos() as f64 / batch as f64;
            let c = (thread_cpu_ns() - c0) as f64 / batch as f64;
            assert_eq!(acc, batch, "a verification failed in variant {}", names[i]);
            cpu[i].push(c / 1000.0);
            wall[i].push(w / 1000.0);
        }
    }

    let mut profiles = Vec::new();
    for (i, n) in names.iter().enumerate() {
        let (mut c, mut w) = (cpu[i].clone(), wall[i].clone());
        profiles.push(serde_json::json!({
            "variant": n,
            "cpu_us": {"p25": pct(&mut c, 0.25), "p50": pct(&mut c, 0.5), "p75": pct(&mut c, 0.75)},
            "wall_us": {"p50": pct(&mut w, 0.5), "p95": pct(&mut w, 0.95)},
        }));
    }
    // Paired per-round ratios, robust to machine load.
    let pairs = [(0usize, 1usize), (0, 2), (0, 3), (1, 2), (3, 2)];
    let mut ratios = Vec::new();
    for (a, b) in pairs {
        let mut r: Vec<f64> = (0..rounds).map(|k| cpu[a][k] / cpu[b][k]).collect();
        ratios.push(serde_json::json!({
            "a": names[a], "b": names[b],
            "p25": pct(&mut r, 0.25), "p50": pct(&mut r, 0.5), "p75": pct(&mut r, 0.75),
        }));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "scheme": "ML-DSA-65",
            "rounds": rounds,
            "batch": batch,
            "method": "interleaved random order per round; per-round mean of a batch; thread CPU time",
            "profiles": profiles,
            "paired_cpu_ratios": ratios,
        }))
        .unwrap()
    );
}
