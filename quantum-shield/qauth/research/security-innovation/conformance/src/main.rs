//! Research-only ACVP conformance and cross-provider interoperability harness
//! for ML-DSA-65. Never a production dependency of QAuth.
//!
//! It checks three ML-DSA providers against the published NIST ACVP vectors
//! (FIPS 204, from the usnistgov/ACVP-Server `internalProjection.json`
//! files, which carry the expected results):
//!   - `pqcrypto-mldsa` =0.1.2 (PQClean), QAuth's current provider;
//!   - `ml-dsa` =0.1.3 (RustCrypto, pure Rust);
//!   - `libcrux-ml-dsa` =0.0.13 (formally verified core, `acvp` feature).
//!
//! Vectors covered for ML-DSA-65 (the set QAuth uses):
//!   - keyGen: seed -> (pk, sk) exact bytes;
//!   - sigGen internal, deterministic (rnd = 0): exact signature bytes;
//!   - sigGen external, pure, deterministic: exact signature bytes;
//!   - sigVer external, pure: accept/reject matches `testPassed`.
//! Then cross-provider interop on the external-pure, empty-context interface
//! QAuth's request proofs and tokens use.
//!
//! Usage: qauth-conformance <acvp-dir>
//! where <acvp-dir> holds ML-DSA-{keyGen,sigGen,sigVer}-FIPS204/internalProjection.json

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

const PARAM: &str = "ML-DSA-65";

fn hx(v: &Value, k: &str) -> Vec<u8> {
    hex::decode(v.get(k).and_then(Value::as_str).unwrap_or("")).expect("hex field")
}

// ---- RustCrypto ml-dsa 0.1.3 --------------------------------------------
mod rc {
    use ml_dsa::{
        B32, EncodedSignature, EncodedVerifyingKey, ExpandedSigningKey, ExpandedSigningKeyBytes,
        MlDsa65, Signature, SigningKey, VerifyingKey,
    };
    use ml_dsa::signature::Keypair;

    type P = MlDsa65;

    pub fn keygen(seed: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let xi = B32::try_from(seed).expect("32-byte seed");
        let sk = SigningKey::<P>::from_seed(&xi);
        let pk = sk.verifying_key().encode().to_vec();
        #[allow(deprecated)]
        let skb = sk.expanded_key().to_expanded().to_vec();
        (pk, skb)
    }

    fn load_sk(sk: &[u8]) -> ExpandedSigningKey<P> {
        let bytes = ExpandedSigningKeyBytes::<P>::try_from(sk).expect("sk size");
        #[allow(deprecated)]
        let k = ExpandedSigningKey::<P>::from_expanded(&bytes);
        k
    }

    pub fn sign_internal_det(sk: &[u8], message: &[u8]) -> Vec<u8> {
        let k = load_sk(sk);
        k.sign_internal(&[message], &B32::default()).encode().to_vec()
    }

    pub fn sign_external_det(sk: &[u8], message: &[u8], ctx: &[u8]) -> Option<Vec<u8>> {
        let k = load_sk(sk);
        k.sign_deterministic(message, ctx).ok().map(|s| s.encode().to_vec())
    }

    pub fn verify_external(pk: &[u8], message: &[u8], ctx: &[u8], sig: &[u8]) -> bool {
        let Ok(enc) = EncodedVerifyingKey::<P>::try_from(pk) else { return false };
        let vk = VerifyingKey::<P>::decode(&enc);
        let Ok(se) = EncodedSignature::<P>::try_from(sig) else { return false };
        let Some(s) = Signature::<P>::decode(&se) else { return false };
        vk.verify_with_context(message, ctx, &s)
    }
}

// ---- libcrux-ml-dsa 0.0.13 ----------------------------------------------
mod lc {
    use libcrux_ml_dsa::ml_dsa_65::{self, MLDSA65SigningKey, MLDSA65Signature, MLDSA65VerificationKey};

    pub fn keygen(seed: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut r = [0u8; 32];
        r.copy_from_slice(seed);
        let kp = ml_dsa_65::generate_key_pair(r);
        (kp.verification_key.as_slice().to_vec(), kp.signing_key.as_slice().to_vec())
    }

    fn sk(sk: &[u8]) -> Option<MLDSA65SigningKey> {
        <[u8; 4032]>::try_from(sk).ok().map(MLDSA65SigningKey::new)
    }
    fn vk(pk: &[u8]) -> Option<MLDSA65VerificationKey> {
        <[u8; 1952]>::try_from(pk).ok().map(MLDSA65VerificationKey::new)
    }
    fn sig(s: &[u8]) -> Option<MLDSA65Signature> {
        <[u8; 3309]>::try_from(s).ok().map(MLDSA65Signature::new)
    }

    pub fn sign_internal_det(skb: &[u8], message: &[u8]) -> Option<Vec<u8>> {
        let k = sk(skb)?;
        ml_dsa_65::sign_internal(&k, message, [0u8; 32]).ok().map(|s| s.as_slice().to_vec())
    }
    pub fn sign_external_det(skb: &[u8], message: &[u8], ctx: &[u8]) -> Option<Vec<u8>> {
        let k = sk(skb)?;
        ml_dsa_65::sign(&k, message, ctx, [0u8; 32]).ok().map(|s| s.as_slice().to_vec())
    }
    pub fn verify_external(pk: &[u8], message: &[u8], ctx: &[u8], s: &[u8]) -> bool {
        let (Some(v), Some(sg)) = (vk(pk), sig(s)) else { return false };
        ml_dsa_65::verify(&v, message, ctx, &sg).is_ok()
    }
}

// ---- PQClean pqcrypto-mldsa 0.1.2 (QAuth's provider) --------------------
mod pq {
    use pqcrypto_mldsa::mldsa65;
    use pqcrypto_traits::sign::{DetachedSignature, PublicKey, SecretKey};

    pub fn verify_external_empty_ctx(pk: &[u8], message: &[u8], sig: &[u8]) -> bool {
        let (Ok(p), Ok(s)) = (mldsa65::PublicKey::from_bytes(pk), mldsa65::DetachedSignature::from_bytes(sig))
        else { return false };
        mldsa65::verify_detached_signature(&s, message, &p).is_ok()
    }
    pub fn sign_external_empty_ctx(sk: &[u8], message: &[u8]) -> Option<Vec<u8>> {
        let s = mldsa65::SecretKey::from_bytes(sk).ok()?;
        Some(mldsa65::detached_sign(message, &s).as_bytes().to_vec())
    }
    pub fn keypair() -> (Vec<u8>, Vec<u8>) {
        let (p, s) = mldsa65::keypair();
        (p.as_bytes().to_vec(), s.as_bytes().to_vec())
    }
}

#[derive(Default)]
struct Tally {
    pass: usize,
    fail: usize,
    skip: usize,
    first_fail: Option<String>,
}
impl Tally {
    fn ok(&mut self, cond: bool, id: String) {
        if cond {
            self.pass += 1;
        } else {
            self.fail += 1;
            self.first_fail.get_or_insert(id);
        }
    }
}

fn groups<'a>(doc: &'a Value) -> impl Iterator<Item = &'a Value> {
    doc["testGroups"].as_array().unwrap().iter()
}

fn is65(g: &Value) -> bool {
    g.get("parameterSet").and_then(Value::as_str) == Some(PARAM)
}

fn report(name: &str, t: &Tally) {
    let status = if t.fail == 0 { "PASS" } else { "FAIL" };
    println!(
        "{{\"suite\":\"{}\",\"status\":\"{}\",\"pass\":{},\"fail\":{},\"skip\":{},\"first_fail\":{}}}",
        name,
        status,
        t.pass,
        t.fail,
        t.skip,
        serde_json::to_string(&t.first_fail).unwrap()
    );
}

fn main() {
    let dir = std::env::args().nth(1).expect("usage: qauth-conformance <acvp-dir>");
    let load = |n: &str| -> Value {
        let p = Path::new(&dir).join(n).join("internalProjection.json");
        serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|_| panic!("read {:?}", p))).unwrap()
    };
    let keygen = load("ML-DSA-keyGen-FIPS204");
    let siggen = load("ML-DSA-sigGen-FIPS204");
    let sigver = load("ML-DSA-sigVer-FIPS204");
    let mut all_pass = true;

    // keyGen: both deterministic providers must reproduce pk and sk exactly.
    for (prov, f) in [("rustcrypto", rc::keygen as fn(&[u8]) -> (Vec<u8>, Vec<u8>)), ("libcrux", lc::keygen)] {
        let mut t = Tally::default();
        for g in groups(&keygen).filter(|g| is65(g)) {
            for tc in g["tests"].as_array().unwrap() {
                let (pk, sk) = f(&hx(tc, "seed"));
                let id = format!("keyGen/{}/tc{}", prov, tc["tcId"]);
                t.ok(pk == hx(tc, "pk") && sk == hx(tc, "sk"), id);
            }
        }
        all_pass &= t.fail == 0;
        report(&format!("keyGen-{}", prov), &t);
    }

    // sigGen internal deterministic (externalMu=false, signatureInterface=internal).
    for (prov, f) in [
        ("rustcrypto", Box::new(|sk: &[u8], m: &[u8]| Some(rc::sign_internal_det(sk, m))) as Box<dyn Fn(&[u8], &[u8]) -> Option<Vec<u8>>>),
        ("libcrux", Box::new(lc::sign_internal_det)),
    ] {
        let mut t = Tally::default();
        for g in groups(&siggen).filter(|g| is65(g)) {
            let internal = g.get("signatureInterface").and_then(Value::as_str) == Some("internal");
            let det = g.get("deterministic").and_then(Value::as_bool) == Some(true);
            let emu = g.get("externalMu").and_then(Value::as_bool) == Some(true);
            if !(internal && det && !emu) {
                continue;
            }
            for tc in g["tests"].as_array().unwrap() {
                let id = format!("sigGen-internal/{}/tc{}", prov, tc["tcId"]);
                match f(&hx(tc, "sk"), &hx(tc, "message")) {
                    Some(s) => t.ok(s == hx(tc, "signature"), id),
                    None => t.ok(false, id),
                }
            }
        }
        all_pass &= t.fail == 0;
        report(&format!("sigGen-internal-{}", prov), &t);
    }

    // sigGen external pure deterministic.
    for (prov, f) in [
        ("rustcrypto", rc::sign_external_det as fn(&[u8], &[u8], &[u8]) -> Option<Vec<u8>>),
        ("libcrux", lc::sign_external_det),
    ] {
        let mut t = Tally::default();
        for g in groups(&siggen).filter(|g| is65(g)) {
            let external = g.get("signatureInterface").and_then(Value::as_str) == Some("external");
            let pure = g.get("preHash").and_then(Value::as_str) == Some("pure");
            let det = g.get("deterministic").and_then(Value::as_bool) == Some(true);
            if !(external && pure && det) {
                continue;
            }
            for tc in g["tests"].as_array().unwrap() {
                let id = format!("sigGen-external/{}/tc{}", prov, tc["tcId"]);
                let ctx = tc.get("context").map(|_| hx(tc, "context")).unwrap_or_default();
                match f(&hx(tc, "sk"), &hx(tc, "message"), &ctx) {
                    Some(s) => t.ok(s == hx(tc, "signature"), id),
                    None => t.ok(false, id),
                }
            }
        }
        all_pass &= t.fail == 0;
        report(&format!("sigGen-external-{}", prov), &t);
    }

    // sigVer external pure: accept/reject must match testPassed.
    for (prov, f) in [
        ("rustcrypto", rc::verify_external as fn(&[u8], &[u8], &[u8], &[u8]) -> bool),
        ("libcrux", lc::verify_external),
    ] {
        let mut t = Tally::default();
        for g in groups(&sigver).filter(|g| is65(g)) {
            let external = g.get("signatureInterface").and_then(Value::as_str) == Some("external");
            let pure = g.get("preHash").and_then(Value::as_str) == Some("pure");
            if !(external && pure) {
                continue;
            }
            for tc in g["tests"].as_array().unwrap() {
                let id = format!("sigVer/{}/tc{}", prov, tc["tcId"]);
                let ctx = tc.get("context").map(|_| hx(tc, "context")).unwrap_or_default();
                let got = f(&hx(tc, "pk"), &hx(tc, "message"), &ctx, &hx(tc, "signature"));
                let want = tc["testPassed"].as_bool().unwrap();
                t.ok(got == want, id);
            }
        }
        all_pass &= t.fail == 0;
        report(&format!("sigVer-external-{}", prov), &t);
    }

    // PQClean (QAuth's provider) sigVer on the valid external-pure,
    // empty-context vectors. PQClean exposes only empty-context detached
    // verification, so only vectors whose context is empty are in scope.
    {
        let mut t = Tally::default();
        for g in groups(&sigver).filter(|g| is65(g)) {
            let external = g.get("signatureInterface").and_then(Value::as_str) == Some("external");
            let pure = g.get("preHash").and_then(Value::as_str) == Some("pure");
            if !(external && pure) {
                continue;
            }
            for tc in g["tests"].as_array().unwrap() {
                let ctx = tc.get("context").map(|_| hx(tc, "context")).unwrap_or_default();
                if !ctx.is_empty() {
                    t.skip += 1;
                    continue;
                }
                let id = format!("sigVer/pqclean/tc{}", tc["tcId"]);
                let got = pq::verify_external_empty_ctx(&hx(tc, "pk"), &hx(tc, "message"), &hx(tc, "signature"));
                t.ok(got == tc["testPassed"].as_bool().unwrap(), id);
            }
        }
        all_pass &= t.fail == 0;
        report("sigVer-external-pqclean-emptyctx", &t);
    }

    // PQClean also verifies the known-good reference signatures from the
    // external-pure sigGen vectors that use an empty context (the interface
    // QAuth uses). These signatures were produced by the ACVP reference
    // implementation, so acceptance is direct NIST-vector evidence.
    {
        let mut t = Tally::default();
        for g in groups(&siggen).filter(|g| is65(g)) {
            let external = g.get("signatureInterface").and_then(Value::as_str) == Some("external");
            let pure = g.get("preHash").and_then(Value::as_str) == Some("pure");
            if !(external && pure) {
                continue;
            }
            for tc in g["tests"].as_array().unwrap() {
                let ctx = tc.get("context").map(|_| hx(tc, "context")).unwrap_or_default();
                if !ctx.is_empty() {
                    t.skip += 1;
                    continue;
                }
                let id = format!("sigGen-ref/pqclean/tc{}", tc["tcId"]);
                t.ok(pq::verify_external_empty_ctx(&hx(tc, "pk"), &hx(tc, "message"), &hx(tc, "signature")), id);
            }
        }
        all_pass &= t.fail == 0;
        report("sigGen-reference-pqclean-emptyctx", &t);
    }

    // Cross-provider interoperability on the external-pure, empty-context
    // interface QAuth actually uses: each signer, each verifier, over a set
    // of messages. Every (signer, verifier) pair must accept.
    {
        let mut t = Tally::default();
        let mut interop: BTreeMap<String, bool> = BTreeMap::new();
        // A deterministic PQClean keypair plus its sk/pk, shared by signers
        // that can load arbitrary keys; libcrux/rustcrypto load this sk too.
        let (pk, sk) = pq::keypair();
        let messages: Vec<Vec<u8>> = vec![b"".to_vec(), b"qauth-interop".to_vec(), vec![0xABu8; 517]];
        type Signer = (&'static str, Box<dyn Fn(&[u8], &[u8]) -> Option<Vec<u8>>>);
        type Verifier = (&'static str, Box<dyn Fn(&[u8], &[u8], &[u8]) -> bool>);
        let signers: Vec<Signer> = vec![
            ("pqclean", Box::new(|sk: &[u8], m: &[u8]| pq::sign_external_empty_ctx(sk, m))),
            ("rustcrypto", Box::new(|sk: &[u8], m: &[u8]| rc::sign_external_det(sk, m, &[]))),
            ("libcrux", Box::new(|sk: &[u8], m: &[u8]| lc::sign_external_det(sk, m, &[]))),
        ];
        let verifiers: Vec<Verifier> = vec![
            ("pqclean", Box::new(|pk: &[u8], m: &[u8], s: &[u8]| pq::verify_external_empty_ctx(pk, m, s))),
            ("rustcrypto", Box::new(|pk: &[u8], m: &[u8], s: &[u8]| rc::verify_external(pk, m, &[], s))),
            ("libcrux", Box::new(|pk: &[u8], m: &[u8], s: &[u8]| lc::verify_external(pk, m, &[], s))),
        ];
        for (sn, sf) in &signers {
            for m in &messages {
                let Some(sig) = sf(&sk, m) else {
                    interop.insert(format!("{}->(sign failed)", sn), false);
                    t.ok(false, format!("interop/{}/sign", sn));
                    continue;
                };
                for (vn, vf) in &verifiers {
                    let accepted = vf(&pk, m, &sig);
                    *interop.entry(format!("{}->{}", sn, vn)).or_insert(true) &= accepted;
                    t.ok(accepted, format!("interop/{}->{}/len{}", sn, vn, m.len()));
                }
            }
        }
        all_pass &= t.fail == 0;
        report("interop-external-empty-ctx", &t);
        println!("INTEROP-MATRIX {}", serde_json::to_string(&interop).unwrap());
    }

    println!("OVERALL {}", if all_pass { "PASS" } else { "FAIL" });
    std::process::exit(if all_pass { 0 } else { 1 });
}
