//! Persistent client identity for the native engine (`qauth-client-v3`).
//!
//! A client's hybrid key pair (Ed25519 + ML-DSA-65) is generated locally and
//! stored sealed: the public half and key ID in clear, the secrets encrypted
//! with XChaCha20-Poly1305 under a wrapping key supplied by a
//! [`KeyWrapper`](crate::keystore::KeyWrapper). The associated data binds the
//! format, profile name, key ID and creation time, so a file cannot be
//! swapped between profiles or edited without the wrapping key, and opening
//! checks that the secrets derive the recorded key ID.
//!
//! Wrapping keys:
//! - [`SoftwareKek`](crate::keystore::SoftwareKek): a 0600 file (servers,
//!   BFFs; provision it from a secrets manager, systemd credentials or a
//!   TPM-sealed secret).
//! - `OsKeychainKek` (feature `os-keychain`, macOS Keychain / Windows
//!   Credential Manager): a random wrapping key kept in the OS credential
//!   store. Other platforms get an explicit error, never a silent in-memory
//!   store.
//!
//! The key file is never exported by the engine; a lost or compromised
//! identity is replaced by generating a new one and enrolling it again (the
//! old key ID is withdrawn by the operator or simply never used again).
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{IssuerSigningKeys, MLDSA_PUBLIC_KEY_SIZE, MLDSA_SECRET_KEY_SIZE};
use crate::error::{QAuthError, Result};
use crate::keyfile::decode_exact;
use crate::keystore::KeyWrapper;

const FORMAT: &str = "qauth-client-key-v1";
const AAD_DOMAIN: &[u8] = b"QAuth/client-identity/v1\0";

fn invalid(m: &str) -> QAuthError {
    QAuthError::InvalidInput(m.to_owned())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientKeyFile {
    format: String,
    profile: String,
    key_id: String,
    created_at: i64,
    ed25519: String,
    mldsa65: String,
    sealed: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Secrets {
    ed25519_secret: String,
    mldsa65_secret: String,
}

impl Drop for Secrets {
    fn drop(&mut self) {
        self.ed25519_secret.zeroize();
        self.mldsa65_secret.zeroize();
    }
}

fn aad(profile: &str, key_id: &str, created_at: i64) -> Vec<u8> {
    let mut a = AAD_DOMAIN.to_vec();
    for part in [profile.as_bytes(), key_id.as_bytes()] {
        a.extend_from_slice(&(part.len() as u32).to_be_bytes());
        a.extend_from_slice(part);
    }
    a.extend_from_slice(&created_at.to_be_bytes());
    a
}

fn valid_profile(profile: &str) -> Result<()> {
    if profile.is_empty()
        || profile.len() > 64
        || !profile
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err(invalid("client profile must be 1-64 of [A-Za-z0-9-_.]"));
    }
    Ok(())
}

/// Seal a client key pair for `profile`.
pub fn seal(
    keys: &IssuerSigningKeys,
    profile: &str,
    created_at: i64,
    wrapper: &dyn KeyWrapper,
) -> Result<String> {
    valid_profile(profile)?;
    let key_id = hex::encode(keys.key_id());
    let ed = Zeroizing::new(keys.ed25519.private_key_bytes());
    let pq = Zeroizing::new(keys.mldsa.private_key_bytes());
    let secrets = Secrets {
        ed25519_secret: URL_SAFE_NO_PAD.encode(*ed),
        mldsa65_secret: URL_SAFE_NO_PAD.encode(&*pq),
    };
    let plain = Zeroizing::new(serde_json::to_vec(&secrets).map_err(|_| invalid("encode"))?);
    let sealed = wrapper.wrap(&plain, &aad(profile, &key_id, created_at))?;
    serde_json::to_string_pretty(&ClientKeyFile {
        format: FORMAT.into(),
        profile: profile.into(),
        key_id,
        created_at,
        ed25519: URL_SAFE_NO_PAD.encode(keys.ed25519.public_key_bytes()),
        mldsa65: URL_SAFE_NO_PAD.encode(keys.mldsa.public_key_bytes()),
        sealed: URL_SAFE_NO_PAD.encode(sealed),
    })
    .map_err(|_| invalid("encode"))
}

/// Open a sealed client key for `profile`.
pub fn open(text: &str, profile: &str, wrapper: &dyn KeyWrapper) -> Result<IssuerSigningKeys> {
    valid_profile(profile)?;
    let file: ClientKeyFile =
        serde_json::from_str(text).map_err(|_| invalid("not a client key"))?;
    if file.format != FORMAT || file.profile != profile {
        return Err(invalid("client key format or profile mismatch"));
    }
    let sealed = URL_SAFE_NO_PAD
        .decode(&file.sealed)
        .map_err(|_| invalid("sealed field"))?;
    let plain = wrapper.unwrap(&sealed, &aad(profile, &file.key_id, file.created_at))?;
    let secrets: Secrets =
        serde_json::from_slice(&plain).map_err(|_| invalid("sealed contents"))?;
    let keys = IssuerSigningKeys::from_bytes(
        &decode_exact(&file.ed25519, 32)?,
        &decode_exact(&secrets.ed25519_secret, 32)?,
        &decode_exact(&file.mldsa65, MLDSA_PUBLIC_KEY_SIZE)?,
        &decode_exact(&secrets.mldsa65_secret, MLDSA_SECRET_KEY_SIZE)?,
    )?;
    if hex::encode(keys.key_id()) != file.key_id {
        return Err(invalid("client key secrets do not match the key ID"));
    }
    Ok(keys)
}

/// Load the identity at `path`, or create it (0600, never overwriting) when
/// the file does not exist yet. Returns the keys and whether they are new.
pub fn load_or_create(
    path: &str,
    profile: &str,
    now: i64,
    wrapper: &dyn KeyWrapper,
) -> Result<(IssuerSigningKeys, bool)> {
    match crate::keyfile::read_private(path, 65_536) {
        Ok(raw) => {
            let text = std::str::from_utf8(&raw).map_err(|_| invalid("client key encoding"))?;
            Ok((open(text, profile, wrapper)?, false))
        },
        Err(_) if !Path::new(path).exists() => {
            let keys = IssuerSigningKeys::generate();
            let text = seal(&keys, profile, now, wrapper)?;
            let mut o = OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o600);
            }
            let mut f = o
                .open(path)
                .map_err(|_| invalid("cannot create client key file"))?;
            f.write_all(text.as_bytes())
                .and_then(|_| f.sync_all())
                .map_err(|_| {
                    let _ = fs::remove_file(path);
                    invalid("cannot write client key file")
                })?;
            Ok((keys, true))
        },
        // Exists but unreadable, too large or not owner-only: refuse.
        Err(_) => Err(invalid("client key file unreadable or not 0600")),
    }
}

/// Wrapping key held in the operating system's credential store.
#[cfg(feature = "os-keychain")]
pub struct OsKeychainKek(crate::crypto::EncryptionKey);

#[cfg(feature = "os-keychain")]
impl OsKeychainKek {
    /// Fetch (or create on first use) the wrapping key for `profile`.
    pub fn for_profile(profile: &str) -> Result<Self> {
        valid_profile(profile)?;
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            let entry = keyring::Entry::new("qauth-client-v3", profile)
                .map_err(|_| invalid("OS credential store unavailable"))?;
            let encoded = match entry.get_password() {
                Ok(v) => Zeroizing::new(v),
                Err(keyring::Error::NoEntry) => {
                    let fresh = Zeroizing::new(URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()));
                    entry
                        .set_password(&fresh)
                        .map_err(|_| invalid("cannot store wrapping key"))?;
                    fresh
                },
                Err(_) => return Err(invalid("OS credential store unavailable")),
            };
            let raw = decode_exact(encoded.trim(), 32)?;
            let mut bytes = [0u8; 32];
            bytes.copy_from_slice(&raw);
            let kek = crate::crypto::EncryptionKey::from_bytes(bytes);
            bytes.zeroize();
            Ok(Self(kek))
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Err(invalid(
                "os-keychain is supported on macOS and Windows only; use a KEK file",
            ))
        }
    }
}

#[cfg(feature = "os-keychain")]
impl KeyWrapper for OsKeychainKek {
    fn wrap(&self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        Ok(self.0.encrypt(plaintext, aad)?.to_bytes())
    }
    fn unwrap(&self, sealed: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let data = crate::crypto::EncryptedData::from_bytes(sealed)?;
        Ok(Zeroizing::new(
            self.0
                .decrypt(&data, aad)
                .map_err(|_| invalid("client key seal does not verify"))?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keystore::SoftwareKek;

    #[test]
    fn seal_open_binds_profile_and_key() {
        let kek = SoftwareKek::from_bytes([3; 32]);
        let keys = IssuerSigningKeys::generate();
        let text = seal(&keys, "phone-1", 100, &kek).unwrap();
        assert!(!text.contains("secret"));
        assert_eq!(
            open(&text, "phone-1", &kek).unwrap().key_id(),
            keys.key_id()
        );
        assert!(open(&text, "phone-2", &kek).is_err(), "profile swap");
        assert!(open(&text, "phone-1", &SoftwareKek::from_bytes([4; 32])).is_err());
        let edited = text.replace("\"created_at\": 100", "\"created_at\": 101");
        assert_ne!(edited, text);
        assert!(open(&edited, "phone-1", &kek).is_err(), "metadata edit");
        assert!(seal(&keys, "bad profile", 1, &kek).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn load_or_create_persists_and_refuses_unsafe_files() {
        use std::os::unix::fs::PermissionsExt;
        let kek = SoftwareKek::from_bytes([5; 32]);
        let dir = std::env::temp_dir().join(format!("qauth-client-id-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("client.key");
        let p = path.to_str().unwrap();
        let (first, created) = load_or_create(p, "app", 1, &kek).unwrap();
        assert!(created);
        let (again, created) = load_or_create(p, "app", 2, &kek).unwrap();
        assert!(!created);
        assert_eq!(
            first.key_id(),
            again.key_id(),
            "same identity across restarts"
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            load_or_create(p, "app", 3, &kek).is_err(),
            "group/world-readable refused"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
