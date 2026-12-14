//! Validate the RFC 10073 composite implementation against the official LAMPS
//! WG test vector for id-MLDSA65-Ed25519-SHA512, and round-trip our signer.
//! Vector: lamps-wg/draft-composite-sigs src/testvectors.json (extracted).

#[path = "composite.rs"]
mod composite;

use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;

fn b64(v: &Value, k: &str) -> Vec<u8> {
    STANDARD.decode(v[k].as_str().unwrap()).unwrap()
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "vectors/mldsa65-ed25519-sha512.json".into());
    let v: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let m = b64(&v, "m");
    let ctx = b64(&v, "ctx");
    let pk = b64(&v, "pk");
    let sk = b64(&v, "sk");
    let s = b64(&v, "s"); // signature over m with EMPTY context
    let s_ctx = b64(&v, "sWithContext"); // signature over m with ctx

    let mut pass = true;
    let mut check = |name: &str, cond: bool| {
        println!("{{\"check\":\"{}\",\"result\":\"{}\"}}", name, if cond { "PASS" } else { "FAIL" });
        pass &= cond;
    };

    // Sizes match RFC 10073 Table 1 / Appendix A.
    check("pk_len_1984", pk.len() == 1984);
    check("sk_len_64", sk.len() == 64);
    check("sig_len_3373", s.len() == 3373 && s_ctx.len() == 3373);

    // 1. Our verifier accepts the official signatures (empty ctx and with ctx).
    check("verify_official_emptyctx", composite::verify(&pk, &m, &[], &s));
    check("verify_official_withctx", composite::verify(&pk, &m, &ctx, &s_ctx));

    // 2. Context binding: the empty-ctx signature must NOT verify under the
    //    non-empty ctx, and vice versa.
    check("ctx_binding_1", !composite::verify(&pk, &m, &ctx, &s));
    check("ctx_binding_2", !composite::verify(&pk, &m, &[], &s_ctx));

    // 3. Tamper: flip one message byte -> reject.
    let mut m2 = m.clone();
    m2[0] ^= 1;
    check("reject_modified_message", !composite::verify(&pk, &m2, &[], &s));

    // 4. Component stripping: neither half alone, nor a half zeroed, verifies.
    let mut half = s.clone();
    for b in half[..composite::MLDSA_SIG_LEN].iter_mut() {
        *b = 0;
    }
    check("reject_zeroed_mldsa_half", !composite::verify(&pk, &m, &[], &half));
    let mut half = s.clone();
    for b in half[composite::MLDSA_SIG_LEN..].iter_mut() {
        *b = 0;
    }
    check("reject_zeroed_ed25519_half", !composite::verify(&pk, &m, &[], &half));

    // 5. Our signer: the public key we derive from sk matches the vector pk,
    //    and our own deterministic signatures verify. (We verify rather than
    //    require byte-equality with the official sig, which may be hedged.)
    let key = composite::CompositeKey::from_sk_bytes(&sk).expect("load sk");
    check("derived_pk_matches_vector", key.public_bytes() == pk);
    let mine = key.sign_deterministic(&m, &[]);
    check("our_signature_verifies_emptyctx", composite::verify(&pk, &m, &[], &mine));
    let mine_ctx = key.sign_deterministic(&m, &ctx);
    check("our_signature_verifies_withctx", composite::verify(&pk, &m, &ctx, &mine_ctx));
    // Our deterministic ML-DSA half is stable across runs.
    let again = key.sign_deterministic(&m, &[]);
    check("our_signing_deterministic", mine == again);

    // Is the official vector deterministic? (informational, not a pass/fail)
    let det_match = mine == s && mine_ctx == s_ctx;
    println!("{{\"info\":\"official_vector_matches_our_deterministic_signing\",\"value\":{}}}", det_match);
    println!("OVERALL {}", if pass { "PASS" } else { "FAIL" });
    std::process::exit(if pass { 0 } else { 1 });
}
