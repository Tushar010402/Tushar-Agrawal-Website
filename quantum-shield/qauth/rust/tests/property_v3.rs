//! Property-based negative tests for every v3 decoder and verifier (stable
//! toolchain; complements the cargo-fuzz targets in fuzz/). Two properties:
//! 1. arbitrary input never panics and is never accepted;
//! 2. any single-byte change to a valid token or proof is rejected.

use std::sync::OnceLock;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use proptest::prelude::*;
use qauth::crypto::{EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys};
use qauth::keystore::{KeySet, SoftwareKek};
use qauth::policy::Policy;
use qauth::token::{ProofBinding, QToken, QTokenPayload, QTokenValidator, TokenType};

const ISSUER: &str = "https://issuer.example.test/";
const AUDIENCE: &str = "https://resource.example.test";

struct Fixture {
    keys: IssuerSigningKeys,
    encryption: [u8; 32],
    token: Vec<u8>,
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let keys = IssuerSigningKeys::generate();
        let encryption = EncryptionKey::generate();
        let payload = QTokenPayload::new(
            b"subject".to_vec(),
            ISSUER.into(),
            vec![AUDIENCE.into()],
            "urn:qauth:test:policy".into(),
            600,
        );
        let token = QToken::create(
            TokenType::Access,
            &payload,
            ProofBinding::new([0; 32], [7; 32], None),
            &keys,
            &encryption,
        )
        .unwrap();
        Fixture {
            encryption: encryption.to_bytes(),
            token: URL_SAFE_NO_PAD.decode(token.encode()).unwrap(),
            keys,
        }
    })
}

fn validator() -> QTokenValidator {
    let f = fixture();
    QTokenValidator::new(
        IssuerVerifyingKeys::from_bytes(
            &f.keys.ed25519.public_key_bytes(),
            &f.keys.mldsa.public_key_bytes(),
        )
        .unwrap(),
        EncryptionKey::from_bytes(f.encryption),
        ISSUER.into(),
        AUDIENCE.into(),
    )
}

#[test]
fn the_fixture_token_validates() {
    let encoded = URL_SAFE_NO_PAD.encode(&fixture().token);
    assert!(validator().validate_string(&encoded).is_ok());
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, .. ProptestConfig::default() })]

    #[test]
    fn arbitrary_token_text_is_never_accepted(s in ".{0,6000}") {
        prop_assert!(validator().validate_string(&s).is_err());
    }

    #[test]
    fn arbitrary_token_bytes_are_never_accepted(bytes in proptest::collection::vec(any::<u8>(), 0..6000)) {
        let encoded = URL_SAFE_NO_PAD.encode(&bytes);
        prop_assert!(validator().validate_string(&encoded).is_err());
    }

    #[test]
    fn any_single_byte_change_to_a_valid_token_is_rejected(index in any::<prop::sample::Index>(), flip in 1u8..=255) {
        let mut raw = fixture().token.clone();
        let i = index.index(raw.len());
        raw[i] ^= flip;
        prop_assert!(validator().validate_string(&URL_SAFE_NO_PAD.encode(&raw)).is_err());
    }

    #[test]
    fn truncated_or_extended_tokens_are_rejected(cut in 0usize..64, extra in proptest::collection::vec(any::<u8>(), 1..8)) {
        let raw = &fixture().token;
        let truncated = &raw[..raw.len().saturating_sub(cut + 1)];
        prop_assert!(validator().validate_string(&URL_SAFE_NO_PAD.encode(truncated)).is_err());
        let mut longer = raw.clone();
        longer.extend_from_slice(&extra);
        prop_assert!(validator().validate_string(&URL_SAFE_NO_PAD.encode(&longer)).is_err());
    }

    #[test]
    fn policy_publication_never_panics(s in ".{0,2000}") {
        let _ = Policy::parse_validated(&s, "urn:x", ISSUER);
    }

    #[test]
    fn key_files_never_panic(s in ".{0,3000}") {
        let kek = SoftwareKek::from_bytes([1; 32]);
        prop_assert!(KeySet::open(&s, &kek).is_err());
        prop_assert!(qauth::client_identity::open(&s, "profile", &kek).is_err());
        prop_assert!(qauth::keyfile::parse_public_keys(&s, &s).is_err());
    }
}

#[cfg(feature = "postgres-state")]
mod proofs {
    use super::*;
    use qauth::authorization::{create_enrollment_proof, pkce_s256, verify_enrollment_proof};

    fn signed() -> &'static (IssuerSigningKeys, Vec<u8>) {
        static P: OnceLock<(IssuerSigningKeys, Vec<u8>)> = OnceLock::new();
        P.get_or_init(|| {
            let keys = IssuerSigningKeys::generate();
            let proof = create_enrollment_proof(&keys, "t", ISSUER, "app").unwrap();
            (keys, URL_SAFE_NO_PAD.decode(proof).unwrap())
        })
    }

    fn public(keys: &IssuerSigningKeys) -> IssuerVerifyingKeys {
        IssuerVerifyingKeys::from_bytes(
            &keys.ed25519.public_key_bytes(),
            &keys.mldsa.public_key_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn the_fixture_proof_verifies() {
        let (keys, raw) = signed();
        let proof = URL_SAFE_NO_PAD.encode(raw);
        assert!(verify_enrollment_proof(&public(keys), "t", ISSUER, "app", &proof).is_ok());
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 256, .. ProptestConfig::default() })]

        #[test]
        fn any_single_byte_change_to_a_valid_proof_is_rejected(index in any::<prop::sample::Index>(), flip in 1u8..=255) {
            let (keys, raw) = signed();
            let mut raw = raw.clone();
            let i = index.index(raw.len());
            raw[i] ^= flip;
            let proof = URL_SAFE_NO_PAD.encode(&raw);
            prop_assert!(verify_enrollment_proof(&public(keys), "t", ISSUER, "app", &proof).is_err());
        }

        #[test]
        fn arbitrary_proofs_are_never_accepted(s in ".{0,5000}") {
            let (keys, _) = signed();
            prop_assert!(verify_enrollment_proof(&public(keys), "t", ISSUER, "app", &s).is_err());
        }

        #[test]
        fn pkce_accepts_exactly_rfc7636_verifiers(s in ".{0,200}") {
            let valid = (43..=128).contains(&s.len())
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
            prop_assert_eq!(pkce_s256(&s).is_ok(), valid);
        }
    }
}
