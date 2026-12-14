//! RFC 10073 Composite ML-DSA, instantiated for id-MLDSA65-Ed25519-SHA512.
//! Research module only; not a QAuth production dependency.
//!
//! M' = Prefix || Label || len(ctx) || ctx || SHA-512(M)
//!   Prefix = "CompositeAlgorithmSignatures2025" (32 bytes)
//!   Label  = "COMPSIG-MLDSA65-Ed25519-SHA512"   (30 bytes)
//! Sign:   mldsaSig = ML-DSA.Sign(skM, M', ctx=Label); tradSig = Ed25519.Sign(skE, M')
//!         signature = mldsaSig(3309) || tradSig(64)
//! Verify: both components must verify over M' (ML-DSA with ctx=Label).
//! EUF-CMA if at least one component is EUF-CMA and PH is collision resistant;
//! NOT SUF-CMA; weak non-separability, limited SNS for the ML-DSA component
//! (RFC 10073 Sections 1.3, 2, 9).

use ed25519_dalek::{Signature as EdSig, Signer, SigningKey as EdSk, Verifier, VerifyingKey as EdVk};
use ml_dsa::{
    B32, EncodedSignature, EncodedVerifyingKey, MlDsa65, Signature as MlSig, SigningKey as MlSk,
    VerifyingKey as MlVk,
};
use ml_dsa::signature::Keypair;
use sha2::{Digest, Sha512};

pub const PREFIX: &[u8] = b"CompositeAlgorithmSignatures2025";
pub const LABEL: &[u8] = b"COMPSIG-MLDSA65-Ed25519-SHA512";
pub const MLDSA_SIG_LEN: usize = 3309;
pub const COMPOSITE_SIG_LEN: usize = MLDSA_SIG_LEN + 64;
pub const COMPOSITE_PK_LEN: usize = 1952 + 32;

/// The composite message representative M' (RFC 10073 Section 2.1).
pub fn message_rep(m: &[u8], ctx: &[u8]) -> Vec<u8> {
    assert!(ctx.len() <= 255, "ctx too long");
    let mut out = Vec::with_capacity(PREFIX.len() + LABEL.len() + 1 + ctx.len() + 64);
    out.extend_from_slice(PREFIX);
    out.extend_from_slice(LABEL);
    out.push(ctx.len() as u8);
    out.extend_from_slice(ctx);
    out.extend_from_slice(&Sha512::digest(m));
    out
}

pub struct CompositeKey {
    ml: MlSk<MlDsa65>,
    ed: EdSk,
}

impl CompositeKey {
    /// Load from the RFC 10073 serialized private key: mldsaSeed(32) || edSeed(32).
    pub fn from_sk_bytes(sk: &[u8]) -> Option<Self> {
        if sk.len() != 64 {
            return None;
        }
        let seed = B32::try_from(&sk[..32]).ok()?;
        let ed = EdSk::from_bytes(&<[u8; 32]>::try_from(&sk[32..]).ok()?);
        Some(Self { ml: MlSk::<MlDsa65>::from_seed(&seed), ed })
    }

    /// Serialized public key: mldsaPK(1952) || edPK(32).
    pub fn public_bytes(&self) -> Vec<u8> {
        let mut out = self.ml.verifying_key().encode().to_vec();
        out.extend_from_slice(self.ed.verifying_key().as_bytes());
        out
    }

    /// Deterministic composite sign (ML-DSA rnd = 0).
    pub fn sign_deterministic(&self, m: &[u8], ctx: &[u8]) -> Vec<u8> {
        let mp = message_rep(m, ctx);
        // ML-DSA.Sign(skM, M', ctx=Label): external pure ML-DSA, deterministic.
        let ml = self.ml.expanded_key().sign_deterministic(&mp, LABEL).expect("ml-dsa sign");
        let mut out = ml.encode().to_vec();
        let ed: EdSig = self.ed.sign(&mp);
        out.extend_from_slice(&ed.to_bytes());
        out
    }
}

/// Verify a composite signature over (m, ctx) with the serialized public key.
pub fn verify(pk: &[u8], m: &[u8], ctx: &[u8], sig: &[u8]) -> bool {
    if pk.len() != COMPOSITE_PK_LEN || sig.len() != COMPOSITE_SIG_LEN {
        return false;
    }
    let mp = message_rep(m, ctx);
    let Ok(mlvk_enc) = EncodedVerifyingKey::<MlDsa65>::try_from(&pk[..1952]) else {
        return false;
    };
    let mlvk = MlVk::<MlDsa65>::decode(&mlvk_enc);
    let Ok(edvk) = EdVk::from_bytes(&<[u8; 32]>::try_from(&pk[1952..]).unwrap()) else {
        return false;
    };
    let Ok(mlsig_enc) = EncodedSignature::<MlDsa65>::try_from(&sig[..MLDSA_SIG_LEN]) else {
        return false;
    };
    let Some(mlsig) = MlSig::<MlDsa65>::decode(&mlsig_enc) else {
        return false;
    };
    let Ok(edsig) = EdSig::from_slice(&sig[MLDSA_SIG_LEN..]) else {
        return false;
    };
    mlvk.verify_with_context(&mp, LABEL, &mlsig) && edvk.verify(&mp, &edsig).is_ok()
}
