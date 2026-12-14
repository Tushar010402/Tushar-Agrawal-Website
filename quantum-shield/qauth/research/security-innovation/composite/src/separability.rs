//! Concrete separability comparison: QAuth's current AND-composition versus
//! the RFC 10073 composite, for the ML-DSA (post-quantum) component.
//!
//! "Separable" here means: can the extracted component signature be presented
//! to a generic standalone ML-DSA verifier (empty context) and be accepted as
//! a valid signature on some message? If yes, a party that reuses the same
//! key for standalone ML-DSA elsewhere could be targeted by a stripped
//! component. RFC 10073 Section 9 claims weak non-separability for both
//! components and a *limited* strong non-separability for the ML-DSA
//! component; this program demonstrates exactly that limited SNS, and its
//! absence in QAuth's current construction.
//!
//! Output: JSON lines, then a verdict. All checks must hold.

#[path = "composite.rs"]
mod composite;

use ed25519_dalek::{Signer, SigningKey as EdSk, Verifier, VerifyingKey as EdVk};
use ml_dsa::{B32, EncodedSignature, EncodedVerifyingKey, MlDsa65, Signature as MlSig, SigningKey as MlSk, VerifyingKey as MlVk};
use pqcrypto_mldsa::mldsa65 as pq;
use pqcrypto_traits::sign::{DetachedSignature, PublicKey};

// QAuth's current domain-separated transcript (mirrors request.rs PROOF_DOMAIN style).
const QAUTH_DOMAIN: &[u8] = b"QAuth/hybrid-request/v3\0";

/// Generic standalone pure ML-DSA verify with EMPTY context (what a plain
/// ML-DSA verifier, QAuth's own PQClean detached verify, or any non-composite
/// consumer would do).
fn generic_mldsa_verify_emptyctx(pk_ml: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    let Ok(enc) = EncodedVerifyingKey::<MlDsa65>::try_from(pk_ml) else { return false };
    let vk = MlVk::<MlDsa65>::decode(&enc);
    let Ok(se) = EncodedSignature::<MlDsa65>::try_from(sig) else { return false };
    let Some(s) = MlSig::<MlDsa65>::decode(&se) else { return false };
    vk.verify_with_context(msg, &[], &s)
}

fn pq_verify(pk: &pq::PublicKey, msg: &[u8], sig: &[u8]) -> bool {
    let Ok(s) = pq::DetachedSignature::from_bytes(sig) else { return false };
    pq::verify_detached_signature(&s, msg, pk).is_ok()
}

fn main() {
    let mut pass = true;
    let mut row = |name: &str, cond: bool, note: &str| {
        println!("{{\"check\":\"{}\",\"holds\":{},\"note\":\"{}\"}}", name, cond, note);
        pass &= cond;
    };

    // ---- QAuth's CURRENT construction -----------------------------------
    // Both components sign the identical transcript T = DOMAIN || body.
    // ML-DSA via PQClean detached (empty context), exactly as QAuth does.
    let (pq_pk, pq_sk) = pq::keypair();
    let body = b"transfer 125000 EUR to acct-7f3a";
    let mut transcript = QAUTH_DOMAIN.to_vec();
    transcript.extend_from_slice(body);
    let cur_mldsa = pq::detached_sign(&transcript, &pq_sk).as_bytes().to_vec();

    // The extracted ML-DSA component is a valid STANDALONE ML-DSA signature on
    // the transcript bytes: a generic empty-ctx verifier accepts it.
    row(
        "current_mldsa_component_is_separable",
        pq_verify(&pq_pk, &transcript, &cur_mldsa)
            && generic_mldsa_verify_emptyctx(pq_pk.as_bytes(), &transcript, &cur_mldsa),
        "QAuth-current ML-DSA half verifies standalone over the transcript (weak non-separability: relies only on the domain prefix and no key reuse)",
    );

    // ---- RFC 10073 COMPOSITE construction -------------------------------
    // ML-DSA component signs M' with ctx = Label.
    let seed = B32::default();
    let _ = MlSk::<MlDsa65>::from_seed(&seed);
    let ed = EdSk::from_bytes(&[7u8; 32]);
    let mut sk = seed.to_vec();
    sk.extend_from_slice(ed.to_bytes().as_slice());
    let key = composite::CompositeKey::from_sk_bytes(&sk).unwrap();
    let pk = key.public_bytes();
    let sig = key.sign_deterministic(body, &[]);
    assert!(composite::verify(&pk, body, &[], &sig), "composite self-check");

    let comp_mldsa = &sig[..composite::MLDSA_SIG_LEN];
    let comp_ml_pk = &pk[..1952];
    let mp = composite::message_rep(body, &[]);

    // The composite ML-DSA half does NOT verify under a generic empty-ctx
    // verifier, over M', over M, or over the transcript: the ctx=Label binds
    // it to the composite scheme (limited strong non-separability, RFC 9.2).
    row(
        "composite_mldsa_not_separable_emptyctx_over_mprime",
        !generic_mldsa_verify_emptyctx(comp_ml_pk, &mp, comp_mldsa),
        "composite ML-DSA half rejected by an empty-ctx verifier over M'",
    );
    row(
        "composite_mldsa_not_separable_over_message",
        !generic_mldsa_verify_emptyctx(comp_ml_pk, body, comp_mldsa),
        "composite ML-DSA half rejected over the original message M",
    );
    // But it DOES verify with the composite's own ctx=Label: so it is bound,
    // not broken.
    let ok_bound = {
        let enc = EncodedVerifyingKey::<MlDsa65>::try_from(comp_ml_pk).unwrap();
        let vk = MlVk::<MlDsa65>::decode(&enc);
        let se = EncodedSignature::<MlDsa65>::try_from(comp_mldsa).unwrap();
        let s = MlSig::<MlDsa65>::decode(&se).unwrap();
        vk.verify_with_context(&mp, composite::LABEL, &s)
    };
    row(
        "composite_mldsa_bound_to_label_ctx",
        ok_bound,
        "composite ML-DSA half verifies only with ctx=Label over M'",
    );

    // ---- Honest asymmetry: the Ed25519 half --------------------------------
    // The composite Ed25519 component signs M' with NO context, so like
    // QAuth-current it remains only WEAKLY non-separable: a generic Ed25519
    // verifier over M' accepts it. The improvement is specifically on the
    // post-quantum component. We state this rather than hide it.
    let comp_ed = &sig[composite::MLDSA_SIG_LEN..];
    let ed_vk = EdVk::from_bytes(&<[u8; 32]>::try_from(&pk[1952..]).unwrap()).unwrap();
    let ed_sig = ed25519_dalek::Signature::from_slice(comp_ed).unwrap();
    row(
        "composite_ed25519_half_still_weakly_separable_over_mprime",
        ed_vk.verify(&mp, &ed_sig).is_ok(),
        "composite Ed25519 half verifies standalone over M' (weak non-separability only; same class as QAuth-current). The composite improves the PQ component, not the classical one",
    );

    // Sanity: a QAuth-current style empty-ctx Ed25519 over transcript.
    let ed_cur = EdSk::from_bytes(&[9u8; 32]);
    let s_ed = ed_cur.sign(&transcript);
    row(
        "current_ed25519_component_is_separable",
        ed_cur.verifying_key().verify(&transcript, &s_ed).is_ok(),
        "QAuth-current Ed25519 half verifies standalone over the transcript",
    );

    println!("VERDICT {}", if pass { "AS_EXPECTED" } else { "UNEXPECTED" });
    std::process::exit(if pass { 0 } else { 1 });
}
