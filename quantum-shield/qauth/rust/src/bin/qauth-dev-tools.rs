//! Explicitly disposable local test fixture key/identity tool. Never deploy
//! or expose as an HTTP endpoint. Does not authenticate a real human.
#[cfg(feature = "oidc-adapter")]
#[path = "dev_tools/mock_oidc.rs"]
mod mock_oidc;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use qauth::authorization::{sign_identity_assertion, IdentityAssertion};
use qauth::crypto::{EncryptionKey, IssuerSigningKeys};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    ed25519: String,
    mldsa65: String,
    ed25519_secret: String,
    mldsa65_secret: String,
}
impl Drop for KeyFile {
    fn drop(&mut self) {
        self.ed25519_secret.zeroize();
        self.mldsa65_secret.zeroize();
    }
}
fn encode(keys: &IssuerSigningKeys) -> KeyFile {
    let ed = Zeroizing::new(keys.ed25519.private_key_bytes());
    let pq = Zeroizing::new(keys.mldsa.private_key_bytes());
    KeyFile {
        ed25519: URL_SAFE_NO_PAD.encode(keys.ed25519.public_key_bytes()),
        mldsa65: URL_SAFE_NO_PAD.encode(keys.mldsa.public_key_bytes()),
        ed25519_secret: URL_SAFE_NO_PAD.encode(*ed),
        mldsa65_secret: URL_SAFE_NO_PAD.encode(&*pq),
    }
}
fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(data)
}
fn init(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    for name in ["issuer", "adapter"] {
        let keys = IssuerSigningKeys::generate();
        let file = encode(&keys);
        let private = Zeroizing::new(serde_json::to_vec(&file)?);
        write(&dir.join(format!("{name}.private.json")), &private)?;
        let public = serde_json::to_vec(
            &serde_json::json!({"ed25519":file.ed25519,"mldsa65":file.mldsa65}),
        )?;
        write(&dir.join(format!("{name}.public.json")), &public)?;
    }
    let encryption = EncryptionKey::generate();
    let raw = Zeroizing::new(encryption.to_bytes());
    let encoded = Zeroizing::new(URL_SAFE_NO_PAD.encode(*raw));
    write(&dir.join("encryption.key"), encoded.as_bytes())?;
    Ok(())
}
fn assertion(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let path = dir.join("adapter.private.json");
    let meta = fs::metadata(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err("unsafe fixture permissions".into());
        }
    }
    if !meta.is_file() || meta.len() > 32768 {
        return Err("invalid fixture file".into());
    }
    let bytes = Zeroizing::new(fs::read(path)?);
    let file: KeyFile = serde_json::from_slice(&bytes)?;
    let ed = Zeroizing::new(URL_SAFE_NO_PAD.decode(&file.ed25519_secret)?);
    let pq = Zeroizing::new(URL_SAFE_NO_PAD.decode(&file.mldsa65_secret)?);
    let keys = IssuerSigningKeys::from_bytes(
        &URL_SAFE_NO_PAD.decode(&file.ed25519)?,
        &ed,
        &URL_SAFE_NO_PAD.decode(&file.mldsa65)?,
        &pq,
    )?;
    let mut input = Zeroizing::new(Vec::new());
    io::stdin().take(8193).read_to_end(&mut input)?;
    if input.len() > 8192 {
        return Err("fixture input too large".into());
    }
    let claims: IdentityAssertion = serde_json::from_slice(&input)?;
    // Only explicitly synthetic test contexts may use the fixture tool.
    if claims.tenant != "mac-fixture"
        || claims.adapter != "mac-fixture-adapter"
        || claims.issuer != "https://qauth.example.test/"
        || claims.subject != "synthetic-user"
    {
        return Err("fixture identity required".into());
    }
    let signed = Zeroizing::new(sign_identity_assertion(&keys, &claims)?);
    io::stdout().write_all(signed.as_bytes())?;
    Ok(())
}
fn main() {
    let args: Vec<String> = env::args().collect();
    if env::var("QAUTH_DEV_TOOLS").ok().as_deref() != Some("1") || args.len() != 3 {
        eprintln!("Disposable test tools only. Explicit opt-in required.");
        std::process::exit(1);
    }
    let result = match args[1].as_str() {
        "init" => init(Path::new(&args[2])),
        "assertion" => assertion(Path::new(&args[2])),
        #[cfg(feature = "oidc-adapter")]
        "oidc-provider" => mock_oidc::run(&args[2]),
        _ => Err("invalid command".into()),
    };
    if result.is_err() {
        eprintln!("Fixture operation failed");
        std::process::exit(1);
    }
}
