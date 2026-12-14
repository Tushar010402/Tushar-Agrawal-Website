//! Issuer key lifecycle tool (sealed software keystore + audited registry).
//!
//! ```text
//! qauth-keys init-kek <path>                       new random KEK file (0600)
//! qauth-keys list                                  public windows and status
//! qauth-keys generate [--activate-in S] [--sign-for S]
//! qauth-keys retire <key_id> --planned|--compromised [--at UNIX]
//! ```
//!
//! Environment: `QAUTH_KEYSTORE_DIR` (0700 directory of `*.keyset.json`),
//! `QAUTH_KEYSTORE_KEK_FILE` (0600; generate/retire), and for the audited
//! registry `QAUTH_TENANT`, `QAUTH_ISSUER`, `QAUTH_ADMIN_DATABASE_URL`
//! (`qauth_admin_runtime` login; verified TLS) and `QAUTH_DEV_DB_NO_TLS=1` for
//! disposable loopback fixtures. Generation is refused without the registry:
//! a key that is not audited is deleted again. Retirement rewrites the sealed
//! file atomically first (the secure direction), then records the change.
//! Running issuers pick changes up on their next keystore reload.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use qauth::keystore::{KeySet, KeyWindow, SoftwareKek};
use qauth::postgres_state::connect_authoritative;
use serde_json::json;
use zeroize::Zeroizing;

type Res<T> = Result<T, String>;

fn env(name: &str) -> Res<String> {
    std::env::var(name).map_err(|_| format!("{name} is required"))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn write_private(path: &Path, data: &[u8], create_new: bool) -> Res<()> {
    let mut o = OpenOptions::new();
    o.write(true);
    if create_new {
        o.create_new(true);
    } else {
        o.create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o
        .open(path)
        .map_err(|_| "cannot write key file".to_string())?;
    f.write_all(data)
        .map_err(|_| "cannot write key file".to_string())?;
    f.sync_all().map_err(|_| "cannot sync key file".to_string())
}

fn set_path(dir: &str, key_id: &str) -> PathBuf {
    Path::new(dir).join(format!("{key_id}.keyset.json"))
}

fn record(set: &KeySet, compromised: bool) -> Res<()> {
    let tenant = env("QAUTH_TENANT")?;
    let issuer = env("QAUTH_ISSUER")?;
    let url = Zeroizing::new(env("QAUTH_ADMIN_DATABASE_URL")?);
    let dev = std::env::var("QAUTH_DEV_DB_NO_TLS").ok().as_deref() == Some("1");
    let mut db =
        connect_authoritative(&url, dev).map_err(|_| "database unavailable".to_string())?;
    let w = &set.window;
    db.execute(
        "SELECT qauth_security.admin_record_issuer_key($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        &[
            &tenant,
            &issuer,
            &w.key_id,
            &URL_SAFE_NO_PAD.encode(set.signing.ed25519.public_key_bytes()),
            &URL_SAFE_NO_PAD.encode(set.signing.mldsa.public_key_bytes()),
            &w.created_at,
            &w.not_before,
            &w.sign_until,
            &w.verify_until,
            &compromised,
        ],
    )
    .map_err(|e| match e.as_db_error() {
        Some(d) if d.code().code() == "P0001" => d.message().to_string(),
        _ => "audit registry refused the change".to_string(),
    })?;
    Ok(())
}

fn window_json(w: &KeyWindow) -> serde_json::Value {
    json!({
        "key_id": w.key_id, "created_at": w.created_at, "not_before": w.not_before,
        "sign_until": w.sign_until, "verify_until": w.verify_until, "status": w.status(now()),
    })
}

fn flag(args: &[String], name: &str) -> Res<Option<i64>> {
    match args.iter().position(|a| a == name) {
        None => Ok(None),
        Some(i) => args
            .get(i + 1)
            .and_then(|v| v.parse().ok())
            .map(Some)
            .ok_or_else(|| format!("{name} needs a number")),
    }
}

fn run(args: &[String]) -> Res<serde_json::Value> {
    match args.first().map(String::as_str) {
        Some("init-kek") => {
            let path = args.get(1).ok_or("usage: init-kek <path>")?;
            let mut raw = Zeroizing::new([0u8; 32]);
            use rand::RngCore;
            rand::rngs::OsRng
                .try_fill_bytes(&mut *raw)
                .map_err(|_| "no entropy".to_string())?;
            let text = Zeroizing::new(URL_SAFE_NO_PAD.encode(*raw));
            write_private(Path::new(path), text.as_bytes(), true)?;
            Ok(json!({"ok": true}))
        },
        Some("list") => {
            let dir = env("QAUTH_KEYSTORE_DIR")?;
            let mut out = Vec::new();
            for entry in fs::read_dir(&dir).map_err(|_| "keystore directory".to_string())? {
                let path = entry.map_err(|_| "keystore directory".to_string())?.path();
                if path.to_string_lossy().ends_with(".keyset.json") {
                    let text =
                        fs::read_to_string(&path).map_err(|_| "unreadable key set".to_string())?;
                    out.push(window_json(
                        &KeySet::peek(&text).map_err(|e| e.to_string())?,
                    ));
                }
            }
            Ok(json!({"ok": true, "keys": out}))
        },
        Some("generate") => {
            let dir = env("QAUTH_KEYSTORE_DIR")?;
            let kek = SoftwareKek::from_file(&env("QAUTH_KEYSTORE_KEK_FILE")?)
                .map_err(|_| "KEK unreadable or not 0600".to_string())?;
            let t = now();
            let activate = flag(args, "--activate-in")?.unwrap_or(0);
            let sign_for = flag(args, "--sign-for")?.unwrap_or(90 * 86_400);
            if !(0..=366 * 86_400).contains(&activate) || !(3600..=400 * 86_400).contains(&sign_for)
            {
                return Err("activate-in 0..366 days, sign-for 1 hour..400 days".into());
            }
            let set = KeySet::generate(t, t + activate, t + activate + sign_for, 0)
                .map_err(|e| e.to_string())?;
            let sealed = set.seal(&kek).map_err(|e| e.to_string())?;
            let path = set_path(&dir, &set.window.key_id);
            write_private(&path, sealed.as_bytes(), true)?;
            if let Err(e) = record(&set, false) {
                // Never leave an unaudited key behind.
                let _ = fs::remove_file(&path);
                return Err(format!("key not created: {e}"));
            }
            Ok(json!({"ok": true, "key": window_json(&set.window)}))
        },
        Some("retire") => {
            let dir = env("QAUTH_KEYSTORE_DIR")?;
            let key_id = args
                .get(1)
                .ok_or("usage: retire <key_id> --planned|--compromised")?;
            if key_id.len() != 64 || !key_id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("key_id must be 64 hex characters".into());
            }
            let compromised = match (
                args.iter().any(|a| a == "--compromised"),
                args.iter().any(|a| a == "--planned"),
            ) {
                (true, false) => true,
                (false, true) => false,
                _ => return Err("choose exactly one of --planned or --compromised".into()),
            };
            let kek = SoftwareKek::from_file(&env("QAUTH_KEYSTORE_KEK_FILE")?)
                .map_err(|_| "KEK unreadable or not 0600".to_string())?;
            let path = set_path(&dir, key_id);
            let raw = qauth::keyfile::read_private(&path.to_string_lossy(), 65_536)
                .map_err(|_| "key set not found or not 0600".to_string())?;
            let text = std::str::from_utf8(&raw).map_err(|_| "key set encoding".to_string())?;
            let mut set = KeySet::open(text, &kek).map_err(|e| e.to_string())?;
            set.retire(flag(args, "--at")?.unwrap_or_else(now), compromised)
                .map_err(|e| e.to_string())?;
            let sealed = set.seal(&kek).map_err(|e| e.to_string())?;
            let tmp = path.with_extension("tmp");
            write_private(&tmp, sealed.as_bytes(), false)?;
            fs::rename(&tmp, &path).map_err(|_| "cannot replace key set".to_string())?;
            record(&set, compromised)
                .map_err(|e| format!("key retired locally; audit failed: {e}"))?;
            Ok(json!({"ok": true, "key": window_json(&set.window), "compromised": compromised}))
        },
        _ => Err("usage: qauth-keys init-kek|list|generate|retire".into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(v) => println!("{v}"),
        Err(e) => {
            println!("{}", json!({"ok": false, "error": e}));
            std::process::exit(1);
        },
    }
}
