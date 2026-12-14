//! Client key enrollment proof of possession.
//!
//! Before an operator enrolls a client key for an application, the client
//! proves it holds BOTH private keys (Ed25519 and ML-DSA-65) by signing a
//! hybrid request proof under a dedicated purpose. The proof binds tenant,
//! issuer, application and the key ID (through the transcript), is valid for
//! the standard proof window, and its nonce is consumed by the database in the
//! enrollment transaction (migration 0007), so it cannot be replayed.
use super::*;
use crate::crypto::IssuerVerifyingKeys;

/// Proof purpose; distinct from code-exchange, session and resource proofs.
pub const ENROLLMENT_PURPOSE: &str = "QAuth/key-enrollment/v3";

fn enrollment_body(tenant: &str, issuer: &str, application: &str) -> Result<Vec<u8>> {
    if tenant.is_empty() || tenant.len() > 128 {
        return Err(denied());
    }
    https_uri(issuer, 512)?;
    application_id(application)?;
    let mut body = Vec::new();
    for field in [tenant, issuer, application] {
        body.extend_from_slice(&(field.len() as u32).to_be_bytes());
        body.extend_from_slice(field.as_bytes());
    }
    Ok(body)
}

/// Client side: prove possession of both keys for enrollment in one
/// application. The target is the issuer URI itself.
pub fn create_enrollment_proof(
    client: &IssuerSigningKeys,
    tenant: &str,
    issuer: &str,
    application: &str,
) -> Result<String> {
    let body = enrollment_body(tenant, issuer, application)?;
    let input = RequestInput {
        method: "POST",
        target: issuer,
        body: Some(&body[..]),
    };
    Ok(HybridRequestProof::create(client, ENROLLMENT_PURPOSE, &input)?.encode())
}

/// A verified enrollment proof. Only obtainable from
/// [`verify_enrollment_proof`]; the nonce must still be consumed atomically.
pub struct VerifiedEnrollment {
    /// Hybrid key ID being enrolled.
    pub key_id: [u8; 32],
    /// Proof nonce to consume in the enrollment transaction.
    pub nonce: [u8; 16],
    /// Last millisecond at which the proof is acceptable.
    pub expires_at_ms: i64,
}

/// Operator side: verify both signatures over the exact enrollment request.
pub fn verify_enrollment_proof(
    client: &IssuerVerifyingKeys,
    tenant: &str,
    issuer: &str,
    application: &str,
    proof: &str,
) -> Result<VerifiedEnrollment> {
    let body = enrollment_body(tenant, issuer, application)?;
    let input = RequestInput {
        method: "POST",
        target: issuer,
        body: Some(&body[..]),
    };
    let decoded = HybridRequestProof::decode(proof)?;
    let expires = decoded.verify(client, &token_reference(ENROLLMENT_PURPOSE), &input)?;
    Ok(VerifiedEnrollment {
        key_id: client.key_id(),
        nonce: decoded.nonce(),
        expires_at_ms: i64::try_from(expires).map_err(|_| denied())?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUER: &str = "https://issuer.example.test/";

    fn public(keys: &IssuerSigningKeys) -> IssuerVerifyingKeys {
        IssuerVerifyingKeys::from_bytes(
            &keys.ed25519.public_key_bytes(),
            &keys.mldsa.public_key_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn enrollment_proof_binds_scope_application_and_key() {
        let keys = IssuerSigningKeys::generate();
        let proof = create_enrollment_proof(&keys, "t1", ISSUER, "app1").unwrap();
        let ok = verify_enrollment_proof(&public(&keys), "t1", ISSUER, "app1", &proof).unwrap();
        assert_eq!(ok.key_id, keys.key_id());

        assert!(verify_enrollment_proof(&public(&keys), "t2", ISSUER, "app1", &proof).is_err());
        assert!(verify_enrollment_proof(
            &public(&keys),
            "t1",
            "https://other.example.test/",
            "app1",
            &proof
        )
        .is_err());
        assert!(verify_enrollment_proof(&public(&keys), "t1", ISSUER, "app2", &proof).is_err());
        let other = IssuerSigningKeys::generate();
        assert!(verify_enrollment_proof(&public(&other), "t1", ISSUER, "app1", &proof).is_err());
    }

    #[test]
    fn enrollment_and_code_exchange_proofs_do_not_cross_verify() {
        let keys = IssuerSigningKeys::generate();
        let body = enrollment_body("t1", ISSUER, "app1").unwrap();
        let input = RequestInput {
            method: "POST",
            target: ISSUER,
            body: Some(&body[..]),
        };
        let exchange = HybridRequestProof::create(&keys, "QAuth/code-exchange/v3", &input)
            .unwrap()
            .encode();
        assert!(verify_enrollment_proof(&public(&keys), "t1", ISSUER, "app1", &exchange).is_err());
    }

    #[test]
    fn enrollment_rejects_invalid_inputs() {
        let keys = IssuerSigningKeys::generate();
        assert!(create_enrollment_proof(&keys, "", ISSUER, "app1").is_err());
        assert!(
            create_enrollment_proof(&keys, "t1", "http://issuer.example.test/", "app1").is_err()
        );
        assert!(create_enrollment_proof(&keys, "t1", ISSUER, "app 1").is_err());
        assert!(
            verify_enrollment_proof(&public(&keys), "t1", ISSUER, "app1", "not-a-proof").is_err()
        );
    }
}
