//! Strict loading of hybrid key material and secrets from files.
//!
//! Private files must be regular files of bounded size and, on Unix, not
//! readable or writable by group or others (mode 0600 or stricter). Keys are
//! canonical unpadded base64url of the exact length; anything else is refused.
//! Errors are deliberately generic so paths and contents never reach logs.
use std::fs;
use std::io::Read;
use std::path::Path;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{
    IssuerSigningKeys, IssuerVerifyingKeys, MLDSA_PUBLIC_KEY_SIZE, MLDSA_SECRET_KEY_SIZE,
};
use crate::error::{QAuthError, Result};

fn invalid() -> QAuthError {
    QAuthError::InvalidProof
}

/// Decode canonical unpadded base64url of exactly `n` bytes.
pub fn decode_exact(s: &str, n: usize) -> Result<Zeroizing<Vec<u8>>> {
    if s.len() != (n * 4).div_ceil(3) {
        return Err(invalid());
    }
    let bytes = Zeroizing::new(URL_SAFE_NO_PAD.decode(s).map_err(|_| invalid())?);
    if bytes.len() != n || URL_SAFE_NO_PAD.encode(&*bytes) != s {
        return Err(invalid());
    }
    Ok(bytes)
}

/// Hybrid public keys from their canonical base64url components.
pub fn parse_public_keys(ed25519: &str, mldsa65: &str) -> Result<IssuerVerifyingKeys> {
    let ed = decode_exact(ed25519, 32)?;
    let pq = decode_exact(mldsa65, MLDSA_PUBLIC_KEY_SIZE)?;
    IssuerVerifyingKeys::from_bytes(ed.as_slice().try_into().map_err(|_| invalid())?, &pq)
}

/// Read a private file: regular, at most `max` bytes, owner-only on Unix.
pub fn read_private(path: &str, max: u64) -> Result<Zeroizing<Vec<u8>>> {
    let mut file = fs::File::open(Path::new(path)).map_err(|_| invalid())?;
    let meta = file.metadata().map_err(|_| invalid())?;
    if !meta.is_file() || meta.len() > max {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(invalid());
        }
    }
    let mut out = Zeroizing::new(Vec::new());
    (&mut file)
        .take(max + 1)
        .read_to_end(&mut out)
        .map_err(|_| invalid())?;
    if out.len() as u64 > max {
        return Err(invalid());
    }
    Ok(out)
}

/// A 32-byte secret stored as canonical base64url text in a private file.
pub fn read_secret32(path: &str) -> Result<Zeroizing<[u8; 32]>> {
    let raw = read_private(path, 128)?;
    let text = std::str::from_utf8(&raw).map_err(|_| invalid())?.trim();
    let bytes = decode_exact(text, 32)?;
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&bytes);
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SigningFile {
    ed25519: String,
    mldsa65: String,
    ed25519_secret: String,
    mldsa65_secret: String,
}

impl Drop for SigningFile {
    fn drop(&mut self) {
        self.ed25519_secret.zeroize();
        self.mldsa65_secret.zeroize();
    }
}

/// Load a hybrid signing key file (`ed25519`, `mldsa65`, `ed25519_secret`,
/// `mldsa65_secret`).
pub fn load_signing_keys(path: &str) -> Result<IssuerSigningKeys> {
    let file = read_private(path, 32_768)?;
    let keys: SigningFile = serde_json::from_slice(&file).map_err(|_| invalid())?;
    let ed = decode_exact(&keys.ed25519, 32)?;
    let pq = decode_exact(&keys.mldsa65, MLDSA_PUBLIC_KEY_SIZE)?;
    let ed_secret = decode_exact(&keys.ed25519_secret, 32)?;
    let pq_secret = decode_exact(&keys.mldsa65_secret, MLDSA_SECRET_KEY_SIZE)?;
    IssuerSigningKeys::from_bytes(&ed, &ed_secret, &pq, &pq_secret)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicFile {
    ed25519: String,
    mldsa65: String,
}

/// Load a hybrid public key file (`ed25519`, `mldsa65`), at most 8 KiB.
pub fn load_public_keys(path: &str) -> Result<IssuerVerifyingKeys> {
    let bytes = fs::read(path).map_err(|_| invalid())?;
    if bytes.len() > 8192 {
        return Err(invalid());
    }
    let keys: PublicFile = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    parse_public_keys(&keys.ed25519, &keys.mldsa65)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_exact_rejects_noncanonical_and_wrong_length() {
        let ok = URL_SAFE_NO_PAD.encode([7u8; 32]);
        assert!(decode_exact(&ok, 32).is_ok());
        assert!(decode_exact(&ok, 31).is_err());
        assert!(decode_exact(&format!("{ok}="), 32).is_err());
        // Same length, non-zero trailing bits: not the canonical encoding.
        let mut bad = ok.clone();
        bad.pop();
        bad.push('B');
        assert!(decode_exact(&bad, 32).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn private_files_must_be_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("qauth-keyfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret.key");
        std::fs::write(&path, URL_SAFE_NO_PAD.encode([1u8; 32])).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_secret32(path.to_str().unwrap()).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(*read_secret32(path.to_str().unwrap()).unwrap(), [1u8; 32]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
