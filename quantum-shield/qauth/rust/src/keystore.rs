//! Issuer key lifecycle: sealed key sets, rotation and revocation.
//!
//! A key set is one hybrid signing pair (Ed25519 + ML-DSA-65) plus the
//! claims-encryption key used with it, identified by the hybrid key ID that
//! every QToken header already carries, so rotation needs no format change.
//!
//! Lifecycle per set (Unix seconds):
//! - `not_before`: first moment it may sign or verify;
//! - `sign_until`: issuance stops; the newest set inside its signing window
//!   signs;
//! - `verify_until`: tokens naming this key ID stop validating. It must be at
//!   least `sign_until + MAX_TOKEN_LIFETIME + MAX_SKEW`, so every token signed
//!   in the window can live out its lifetime (rotation overlap is bounded by
//!   the access-token lifetime).
//!
//! Compromise response: `retire` with `now` sets both bounds to the present,
//! so the key immediately stops signing AND verifying.
//!
//! Storage (software keystore with envelope encryption): each set is a JSON
//! file whose secrets are sealed with XChaCha20-Poly1305 under a 32-byte
//! key-encryption key (KEK). The associated data binds the format, key ID and
//! all three bounds, so nobody without the KEK can extend, shorten or swap
//! validity windows or secrets. The KEK is supplied through a [`KeyWrapper`];
//! [`SoftwareKek`] reads it from a 0600 file. A KMS/HSM wrapper implements the
//! same trait (none is bundled: no provider is selected yet).
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{
    EncryptedData, EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys, MLDSA_PUBLIC_KEY_SIZE,
    MLDSA_SECRET_KEY_SIZE, XCHACHA20_NONCE_SIZE,
};
use crate::error::{QAuthError, Result};
use crate::keyfile::decode_exact;

/// Longest token lifetime the issuer emits (access tokens, seconds).
pub const MAX_TOKEN_LIFETIME: i64 = 600;
/// Largest accepted clock skew (seconds).
pub const MAX_SKEW: i64 = 300;
const FORMAT: &str = "qauth-keystore-v1";
const AAD_DOMAIN: &[u8] = b"QAuth/keystore/v1\0";

fn invalid(m: &str) -> QAuthError {
    QAuthError::InvalidInput(m.to_owned())
}

/// Wraps and unwraps key-set secrets. Implementations: [`SoftwareKek`];
/// cloud KMS or HSM integrations implement the same contract.
pub trait KeyWrapper {
    /// Seal `plaintext` with `aad`.
    fn wrap(&self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>>;
    /// Open sealed bytes; must fail on any change to the bytes or `aad`.
    fn unwrap(&self, sealed: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>>;
}

/// KEK held in a local private file (base64url, 32 bytes, mode 0600).
pub struct SoftwareKek(EncryptionKey);

impl SoftwareKek {
    /// Load from a private file.
    pub fn from_file(path: &str) -> Result<Self> {
        let raw = crate::keyfile::read_secret32(path)?;
        Ok(Self(EncryptionKey::from_bytes(*raw)))
    }
    /// Wrap raw bytes (tests and tooling).
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(EncryptionKey::from_bytes(bytes))
    }
}

impl KeyWrapper for SoftwareKek {
    fn wrap(&self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        Ok(self.0.encrypt(plaintext, aad)?.to_bytes())
    }
    fn unwrap(&self, sealed: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if sealed.len() < XCHACHA20_NONCE_SIZE + 16 {
            return Err(invalid("sealed key set too short"));
        }
        let data = EncryptedData::from_bytes(sealed)?;
        Ok(Zeroizing::new(
            self.0
                .decrypt(&data, aad)
                .map_err(|_| invalid("key set seal does not verify"))?,
        ))
    }
}

/// Public lifecycle metadata of a key set (safe to print or publish).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyWindow {
    /// Hybrid key ID, lowercase hex.
    pub key_id: String,
    /// Creation time.
    pub created_at: i64,
    /// Earliest use.
    pub not_before: i64,
    /// Issuance stops.
    pub sign_until: i64,
    /// Verification stops.
    pub verify_until: i64,
}

impl KeyWindow {
    fn check(&self) -> Result<()> {
        // Verification must outlast signing by the token lifetime plus skew;
        // verify_until == sign_until is only produced by compromise retirement.
        let overlap_ok = self.verify_until
            >= self
                .sign_until
                .saturating_add(MAX_TOKEN_LIFETIME + MAX_SKEW)
            || self.verify_until == self.sign_until;
        if self.not_before < 0 || self.sign_until <= self.not_before || !overlap_ok {
            return Err(invalid("invalid key validity window"));
        }
        Ok(())
    }

    fn aad(&self) -> Vec<u8> {
        let mut aad = AAD_DOMAIN.to_vec();
        aad.extend_from_slice(self.key_id.as_bytes());
        for v in [
            self.created_at,
            self.not_before,
            self.sign_until,
            self.verify_until,
        ] {
            aad.extend_from_slice(&v.to_be_bytes());
        }
        aad
    }

    /// Status at `now`: "pending", "signing", "verifying" or "retired".
    pub fn status(&self, now: i64) -> &'static str {
        if now < self.not_before {
            "pending"
        } else if now < self.sign_until {
            "signing"
        } else if now < self.verify_until {
            "verifying"
        } else {
            "retired"
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SealedFile {
    format: String,
    #[serde(flatten)]
    window: KeyWindow,
    ed25519: String,
    mldsa65: String,
    sealed: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Secrets {
    ed25519_secret: String,
    mldsa65_secret: String,
    encryption_key: String,
}

impl Drop for Secrets {
    fn drop(&mut self) {
        self.ed25519_secret.zeroize();
        self.mldsa65_secret.zeroize();
        self.encryption_key.zeroize();
    }
}

/// An opened key set.
pub struct KeySet {
    /// Lifecycle metadata.
    pub window: KeyWindow,
    /// Hybrid signing keys.
    pub signing: IssuerSigningKeys,
    /// Claims-encryption key used with this set.
    pub encryption: EncryptionKey,
}

impl KeySet {
    /// Generate a fresh set. `not_before` may not lie in the past by more
    /// than a minute; the verification window is extended to the minimum
    /// overlap automatically when `verify_until` is shorter.
    pub fn generate(now: i64, not_before: i64, sign_until: i64, verify_until: i64) -> Result<Self> {
        if not_before < now - 60 {
            return Err(invalid("not_before may not be backdated"));
        }
        let signing = IssuerSigningKeys::generate();
        let window = KeyWindow {
            key_id: hex::encode(signing.key_id()),
            created_at: now,
            not_before,
            sign_until,
            verify_until: verify_until.max(sign_until + MAX_TOKEN_LIFETIME + MAX_SKEW),
        };
        window.check()?;
        Ok(Self {
            window,
            signing,
            encryption: EncryptionKey::generate(),
        })
    }

    /// Public verification keys.
    pub fn verifying(&self) -> Result<IssuerVerifyingKeys> {
        IssuerVerifyingKeys::from_bytes(
            &self.signing.ed25519.public_key_bytes(),
            &self.signing.mldsa.public_key_bytes(),
        )
    }

    /// Serialize and seal for storage.
    pub fn seal(&self, wrapper: &dyn KeyWrapper) -> Result<String> {
        self.window.check()?;
        let ed = Zeroizing::new(self.signing.ed25519.private_key_bytes());
        let pq = Zeroizing::new(self.signing.mldsa.private_key_bytes());
        let enc = Zeroizing::new(self.encryption.to_bytes());
        let secrets = Secrets {
            ed25519_secret: URL_SAFE_NO_PAD.encode(*ed),
            mldsa65_secret: URL_SAFE_NO_PAD.encode(&*pq),
            encryption_key: URL_SAFE_NO_PAD.encode(*enc),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&secrets).map_err(|_| invalid("encode"))?);
        let sealed = wrapper.wrap(&plain, &self.window.aad())?;
        serde_json::to_string_pretty(&SealedFile {
            format: FORMAT.into(),
            window: self.window.clone(),
            ed25519: URL_SAFE_NO_PAD.encode(self.signing.ed25519.public_key_bytes()),
            mldsa65: URL_SAFE_NO_PAD.encode(self.signing.mldsa.public_key_bytes()),
            sealed: URL_SAFE_NO_PAD.encode(sealed),
        })
        .map_err(|_| invalid("encode"))
    }

    /// Read only the public window of a sealed file (no KEK needed).
    pub fn peek(text: &str) -> Result<KeyWindow> {
        let file: SealedFile = serde_json::from_str(text).map_err(|_| invalid("not a key set"))?;
        if file.format != FORMAT {
            return Err(invalid("unsupported keystore format"));
        }
        Ok(file.window)
    }

    /// Open a sealed file, checking the seal, the window and that the
    /// secrets match the declared public keys and key ID.
    pub fn open(text: &str, wrapper: &dyn KeyWrapper) -> Result<Self> {
        let file: SealedFile = serde_json::from_str(text).map_err(|_| invalid("not a key set"))?;
        if file.format != FORMAT {
            return Err(invalid("unsupported keystore format"));
        }
        file.window.check()?;
        let sealed = URL_SAFE_NO_PAD
            .decode(&file.sealed)
            .map_err(|_| invalid("sealed field"))?;
        let plain = wrapper.unwrap(&sealed, &file.window.aad())?;
        let secrets: Secrets =
            serde_json::from_slice(&plain).map_err(|_| invalid("sealed contents"))?;
        let ed = decode_exact(&file.ed25519, 32)?;
        let pq = decode_exact(&file.mldsa65, MLDSA_PUBLIC_KEY_SIZE)?;
        let ed_s = decode_exact(&secrets.ed25519_secret, 32)?;
        let pq_s = decode_exact(&secrets.mldsa65_secret, MLDSA_SECRET_KEY_SIZE)?;
        let enc = decode_exact(&secrets.encryption_key, 32)?;
        let signing = IssuerSigningKeys::from_bytes(&ed, &ed_s, &pq, &pq_s)?;
        if hex::encode(signing.key_id()) != file.window.key_id
            || signing.ed25519.public_key_bytes() != ed.as_slice()
        {
            return Err(invalid("key set secrets do not match its key ID"));
        }
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&enc);
        let encryption = EncryptionKey::from_bytes(raw);
        raw.zeroize();
        Ok(Self {
            window: file.window,
            signing,
            encryption,
        })
    }

    /// Shorten the window (planned retirement or compromise). Windows can
    /// only shrink. With `compromised`, signing and verification both end at
    /// `at`; otherwise signing ends at `at` and verification keeps the
    /// minimum overlap.
    pub fn retire(&mut self, at: i64, compromised: bool) -> Result<()> {
        if compromised {
            let end = at.max(self.window.not_before);
            self.window.sign_until = self.window.sign_until.min(end);
            self.window.verify_until = self.window.sign_until;
            if self.window.sign_until <= self.window.not_before {
                // Never-used key: collapse to an empty, closed window.
                self.window.sign_until = self.window.not_before + 1;
                self.window.verify_until = self.window.sign_until;
            }
        } else {
            let sign_until = self
                .window
                .sign_until
                .min(at.max(self.window.not_before + 1));
            self.window.sign_until = sign_until;
            self.window.verify_until = self
                .window
                .verify_until
                .min(sign_until + MAX_TOKEN_LIFETIME + MAX_SKEW);
        }
        Ok(())
    }
}

/// All usable key sets of one issuer.
#[derive(Default)]
pub struct Keyring {
    sets: HashMap<String, KeySet>,
}

impl Keyring {
    /// Build from opened sets; duplicate key IDs are refused.
    pub fn new(sets: Vec<KeySet>) -> Result<Self> {
        let mut map = HashMap::new();
        for set in sets {
            if map.insert(set.window.key_id.clone(), set).is_some() {
                return Err(invalid("duplicate key ID in keystore"));
            }
        }
        Ok(Self { sets: map })
    }

    /// Load every `*.keyset.json` in `dir` (files must be 0600).
    pub fn load_dir(dir: &str, wrapper: &dyn KeyWrapper) -> Result<Self> {
        let mut sets = Vec::new();
        let entries = fs::read_dir(Path::new(dir)).map_err(|_| invalid("keystore directory"))?;
        for entry in entries {
            let path = entry.map_err(|_| invalid("keystore directory"))?.path();
            let name = path.to_string_lossy().into_owned();
            if !name.ends_with(".keyset.json") {
                continue;
            }
            let raw = crate::keyfile::read_private(&name, 65_536)?;
            let text = std::str::from_utf8(&raw).map_err(|_| invalid("key set encoding"))?;
            sets.push(KeySet::open(text, wrapper)?);
        }
        Self::new(sets)
    }

    /// The set that signs at `now`: the newest one inside its signing window.
    pub fn signing(&self, now: i64) -> Result<&KeySet> {
        self.sets
            .values()
            .filter(|s| s.window.not_before <= now && now < s.window.sign_until)
            .max_by_key(|s| (s.window.not_before, s.window.key_id.clone()))
            .ok_or_else(|| QAuthError::RevocationError("No signing key is active".into()))
    }

    /// The set a token names, if it may still verify at `now`.
    pub fn verifying(&self, key_id: &[u8; 32], now: i64) -> Option<&KeySet> {
        self.sets.get(&hex::encode(key_id)).filter(|s| {
            s.window.not_before.saturating_sub(MAX_SKEW) <= now && now < s.window.verify_until
        })
    }

    /// Public metadata of every set still able to verify at `now`.
    pub fn published(&self, now: i64) -> Vec<&KeySet> {
        let mut v: Vec<&KeySet> = self
            .sets
            .values()
            .filter(|s| now < s.window.verify_until)
            .collect();
        v.sort_by_key(|s| s.window.not_before);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    #[test]
    fn seal_open_round_trip_and_tamper_detection() {
        let kek = SoftwareKek::from_bytes([7; 32]);
        let set = KeySet::generate(1_000, 1_000, 1_000 + 90 * DAY, 0).unwrap();
        assert_eq!(set.window.verify_until, set.window.sign_until + 900);
        let text = set.seal(&kek).unwrap();
        assert!(!text.contains("secret"), "no plaintext secret fields");
        let opened = KeySet::open(&text, &kek).unwrap();
        assert_eq!(opened.window, set.window);
        assert_eq!(opened.signing.key_id(), set.signing.key_id());
        assert_eq!(opened.encryption.to_bytes(), set.encryption.to_bytes());
        assert_eq!(KeySet::peek(&text).unwrap(), set.window);

        // Wrong KEK.
        assert!(KeySet::open(&text, &SoftwareKek::from_bytes([8; 32])).is_err());
        // Extending validity without the KEK breaks the seal.
        let longer = text.replace(
            &format!("\"verify_until\": {}", set.window.verify_until),
            &format!("\"verify_until\": {}", set.window.verify_until + 365 * DAY),
        );
        assert_ne!(longer, text);
        assert!(KeySet::open(&longer, &kek).is_err());
        // Swapping the public half for another set's breaks the binding.
        let other = KeySet::generate(1_000, 1_000, 1_000 + DAY, 0).unwrap();
        let other_text = other.seal(&kek).unwrap();
        let swapped = text.replace(
            &serde_json::from_str::<serde_json::Value>(&text).unwrap()["sealed"]
                .as_str()
                .unwrap()
                .to_string(),
            serde_json::from_str::<serde_json::Value>(&other_text).unwrap()["sealed"]
                .as_str()
                .unwrap(),
        );
        assert!(KeySet::open(&swapped, &kek).is_err());
    }

    #[test]
    fn windows_enforce_minimum_overlap_and_no_backdating() {
        assert!(
            KeySet::generate(10_000, 5_000, 20_000, 0).is_err(),
            "backdated"
        );
        assert!(
            KeySet::generate(10_000, 10_000, 10_000, 0).is_err(),
            "empty signing window"
        );
        let w = KeyWindow {
            key_id: "00".into(),
            created_at: 0,
            not_before: 0,
            sign_until: 100,
            verify_until: 200,
        };
        assert!(
            w.check().is_err(),
            "verification shorter than token lifetime + skew"
        );
    }

    #[test]
    fn rotation_overlap_and_compromise() {
        let t0 = 1_000_000;
        let old = KeySet::generate(t0, t0, t0 + 30 * DAY, 0).unwrap();
        let new = KeySet::generate(t0, t0 + 10 * DAY, t0 + 60 * DAY, 0).unwrap();
        let old_id = old.signing.key_id();
        let new_id = new.signing.key_id();
        let ring = Keyring::new(vec![old, new]).unwrap();
        // Before the new set activates, the old one signs.
        assert_eq!(ring.signing(t0 + DAY).unwrap().signing.key_id(), old_id);
        // After activation the newer set signs; both still verify.
        let t1 = t0 + 11 * DAY;
        assert_eq!(ring.signing(t1).unwrap().signing.key_id(), new_id);
        assert!(ring.verifying(&old_id, t1).is_some());
        // Old tokens verify until the old window closes.
        let old_end = t0 + 30 * DAY + 900;
        assert!(ring.verifying(&old_id, old_end - 1).is_some());
        assert!(ring.verifying(&old_id, old_end).is_none());
        assert!(ring.verifying(&[9; 32], t1).is_none(), "unknown key");
        assert_eq!(ring.published(t1).len(), 2);

        // Compromise: the key stops signing and verifying immediately.
        let mut set = KeySet::generate(t0, t0, t0 + 30 * DAY, 0).unwrap();
        let id = set.signing.key_id();
        set.retire(t0 + DAY, true).unwrap();
        let ring = Keyring::new(vec![set]).unwrap();
        assert!(ring.verifying(&id, t0 + DAY - 1).is_some());
        assert!(ring.verifying(&id, t0 + DAY).is_none());
        assert!(
            ring.signing(t0 + DAY).is_err(),
            "no signing key: issuance fails closed"
        );

        // Planned retirement keeps the minimum overlap for issued tokens.
        let mut planned = KeySet::generate(t0, t0, t0 + 30 * DAY, 0).unwrap();
        planned.retire(t0 + DAY, false).unwrap();
        assert_eq!(planned.window.sign_until, t0 + DAY);
        assert_eq!(planned.window.verify_until, t0 + DAY + 900);
        // Windows never grow.
        planned.retire(t0 + 40 * DAY, false).unwrap();
        assert_eq!(planned.window.sign_until, t0 + DAY);
    }

    #[test]
    fn duplicate_key_ids_refused() {
        let kek = SoftwareKek::from_bytes([1; 32]);
        let set = KeySet::generate(1_000, 1_000, 1_000 + DAY, 0).unwrap();
        let text = set.seal(&kek).unwrap();
        let a = KeySet::open(&text, &kek).unwrap();
        let b = KeySet::open(&text, &kek).unwrap();
        assert!(Keyring::new(vec![a, b]).is_err());
    }
}
