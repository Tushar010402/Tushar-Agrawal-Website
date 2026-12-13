//! Published, externally generated test vectors for the primitives QAuth v3
//! depends on. These are not self-generated round trips: every expected value
//! comes from the cited document. Sources are recorded next to each test.
//!
//! What they establish: the pinned providers agree with the published values
//! for the operations QAuth uses. What they do not establish: FIPS 204
//! key-generation or signing conformance (pqcrypto-mldsa 0.1.2 exposes no
//! seeded keygen or deterministic signing, so ACVP keyGen/sigGen vectors cannot
//! be applied), any FIPS validation, or the security of the QAuth protocol.

use pqcrypto_mldsa::mldsa65;
use pqcrypto_traits::sign::{DetachedSignature, PublicKey};
use qauth::crypto::{
    sha256, Ed25519KeyPair, EncryptedData, EncryptionKey, IssuerVerifyingKeys,
    MLDSA_PUBLIC_KEY_SIZE, MLDSA_SIGNATURE_SIZE,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SigVer {
    tc_id: u32,
    pk: String,
    message: String,
    context: String,
    signature: String,
    test_passed: bool,
    reason: String,
}

#[derive(Deserialize)]
struct SigVerFile {
    source: String,
    tests: Vec<SigVer>,
}

fn unhex(s: &str) -> Vec<u8> {
    hex::decode(s).expect("vector hex")
}

/// NIST ACVP ML-DSA sigVer (FIPS 204), ML-DSA-65, external interface, pure
/// (no pre-hash). Source commit and selection are recorded in the fixture.
#[test]
fn acvp_mldsa65_signature_verification() {
    let file: SigVerFile =
        serde_json::from_str(include_str!("vectors/acvp-mldsa65-sigver-pure.json")).unwrap();
    assert!(file.source.contains("usnistgov/ACVP-Server"));
    assert_eq!(file.tests.len(), 15);
    let (mut valid, mut invalid, mut empty_ctx) = (0, 0, 0);
    for t in &file.tests {
        let pk_bytes = unhex(&t.pk);
        let sig_bytes = unhex(&t.signature);
        let msg = unhex(&t.message);
        let ctx = unhex(&t.context);
        assert_eq!(pk_bytes.len(), MLDSA_PUBLIC_KEY_SIZE, "tcId {}", t.tc_id);
        assert_eq!(sig_bytes.len(), MLDSA_SIGNATURE_SIZE, "tcId {}", t.tc_id);
        let pk = mldsa65::PublicKey::from_bytes(&pk_bytes).unwrap();
        let sig = mldsa65::DetachedSignature::from_bytes(&sig_bytes).unwrap();
        let accepted = mldsa65::verify_detached_signature_ctx(&sig, &msg, &ctx, &pk).is_ok();
        assert_eq!(
            accepted, t.test_passed,
            "tcId {} ({}): provider disagrees with ACVP",
            t.tc_id, t.reason
        );
        if ctx.is_empty() {
            // QAuth calls the context-free API (empty context, FIPS 204 pure).
            empty_ctx += 1;
            let qauth_call = mldsa65::verify_detached_signature(&sig, &msg, &pk).is_ok();
            assert_eq!(
                qauth_call, t.test_passed,
                "tcId {} empty-context API",
                t.tc_id
            );
        }
        // QAuth's key parser accepts every NIST public key of the right size.
        let ed = Ed25519KeyPair::from_bytes(&[7u8; 32])
            .unwrap()
            .public_key_bytes();
        assert!(IssuerVerifyingKeys::from_bytes(&ed, &pk_bytes).is_ok());
        if t.test_passed {
            valid += 1;
        } else {
            invalid += 1;
        }
    }
    assert_eq!((valid, invalid), (3, 12));
    assert_eq!(empty_ctx, 1);
}

/// RFC 8032 section 7.1, TEST 1 (Ed25519, empty message), through QAuth's
/// own key type. https://www.rfc-editor.org/rfc/rfc8032#section-7.1
#[test]
fn rfc8032_ed25519_test_1() {
    let secret: [u8; 32] =
        unhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
            .try_into()
            .unwrap();
    let keys = Ed25519KeyPair::from_bytes(&secret).unwrap();
    assert_eq!(
        hex::encode(keys.public_key_bytes()),
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
    );
    assert_eq!(
        hex::encode(keys.sign(b"")),
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155\
         5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    );
}

/// draft-irtf-cfrg-xchacha-03 appendix A.3.1 (AEAD_XCHACHA20_POLY1305),
/// decrypted through QAuth's EncryptionKey, plus tamper rejection.
/// https://datatracker.ietf.org/doc/html/draft-irtf-cfrg-xchacha-03#appendix-A.3.1
#[test]
fn xchacha20_poly1305_draft_a_3_1() {
    let key: [u8; 32] = unhex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f")
        .try_into()
        .unwrap();
    let nonce: [u8; 24] = unhex("404142434445464748494a4b4c4d4e4f5051525354555657")
        .try_into()
        .unwrap();
    let aad = unhex("50515253c0c1c2c3c4c5c6c7");
    let mut ciphertext = unhex(
        "bd6d179d3e83d43b9576579493c0e939572a1700252bfaccbed2902c21396cbb\
         731c7f1b0b4aa6440bf3a82f4eda7e39ae64c6708c54c216cb96b72e1213b452\
         2f8c9ba40db5d945b11b69b982c1bb9e3f3fac2bc369488f76b2383565d3fff9\
         21f9664c97637da9768812f615c68b13b52e",
    );
    ciphertext.extend(unhex("c0875924c1c7987947deafd8780acf49"));
    let enc = EncryptionKey::from_bytes(key);
    let plain = enc
        .decrypt(
            &EncryptedData {
                nonce,
                ciphertext: ciphertext.clone(),
            },
            &aad,
        )
        .unwrap();
    assert_eq!(
        plain,
        b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip \
for the future, sunscreen would be it."
    );
    let mut tampered = ciphertext.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert!(enc
        .decrypt(
            &EncryptedData {
                nonce,
                ciphertext: tampered
            },
            &aad
        )
        .is_err());
    assert!(enc
        .decrypt(&EncryptedData { nonce, ciphertext }, b"other aad")
        .is_err());
}

/// RFC 7636 appendix B (PKCE S256), through QAuth's pkce_s256.
/// https://www.rfc-editor.org/rfc/rfc7636#appendix-B
#[cfg(feature = "postgres-state")]
#[test]
fn rfc7636_pkce_s256_appendix_b() {
    assert_eq!(
        qauth::authorization::pkce_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").unwrap(),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

/// QAuth key ID = SHA-256("QAuth/Ed25519-ML-DSA-65/key-id/v3\0" || ed25519_pk
/// || mldsa65_pk), recomputed independently here from published keys (RFC
/// 8032 TEST 1 and the first ACVP vector). Pins the v3 key-ID format.
#[test]
fn v3_key_id_derivation() {
    let file: SigVerFile =
        serde_json::from_str(include_str!("vectors/acvp-mldsa65-sigver-pure.json")).unwrap();
    let pq = unhex(&file.tests[0].pk);
    let ed: [u8; 32] = unhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
        .try_into()
        .unwrap();
    let mut transcript = b"QAuth/Ed25519-ML-DSA-65/key-id/v3\0".to_vec();
    transcript.extend_from_slice(&ed);
    transcript.extend_from_slice(&pq);
    let keys = IssuerVerifyingKeys::from_bytes(&ed, &pq).unwrap();
    assert_eq!(keys.key_id(), sha256(&transcript));
}
