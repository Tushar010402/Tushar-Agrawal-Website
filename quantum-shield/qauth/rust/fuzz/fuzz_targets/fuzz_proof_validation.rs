//! Fuzz the v3 hybrid request proof decoder and verifier (via the
//! key-enrollment purpose). Arbitrary input must never panic and never verify.
#![no_main]

use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use qauth::authorization::verify_enrollment_proof;
use qauth::crypto::{IssuerSigningKeys, IssuerVerifyingKeys};

fn keys() -> &'static IssuerVerifyingKeys {
    static K: OnceLock<IssuerVerifyingKeys> = OnceLock::new();
    K.get_or_init(|| {
        let k = IssuerSigningKeys::generate();
        IssuerVerifyingKeys::from_bytes(&k.ed25519.public_key_bytes(), &k.mldsa.public_key_bytes())
            .unwrap()
    })
}

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        assert!(verify_enrollment_proof(keys(), "t", "https://issuer.example.test/", "app", text).is_err());
    }
});
