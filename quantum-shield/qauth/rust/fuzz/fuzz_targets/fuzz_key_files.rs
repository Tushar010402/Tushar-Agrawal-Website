//! Fuzz sealed key-set, client-identity and public-key parsers.
#![no_main]

use libfuzzer_sys::fuzz_target;
use qauth::keystore::{KeySet, SoftwareKek};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let kek = SoftwareKek::from_bytes([1; 32]);
    assert!(KeySet::open(text, &kek).is_err());
    let _ = KeySet::peek(text);
    assert!(qauth::client_identity::open(text, "fuzz", &kek).is_err());
    assert!(qauth::keyfile::parse_public_keys(text, text).is_err());
});
