//! Experimental shared native client engine. One process, one ephemeral
//! hybrid keypair; EOF destroys the session. Never expose this IPC over a
//! network or share the process between users. No private-key export.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use qauth::authorization::{
    create_code_exchange_proof, create_enrollment_proof, create_session_proof,
    generate_pkce_verifier, pkce_s256, CodeExchange, SessionOperation, SessionRequest,
};
use qauth::crypto::IssuerSigningKeys;
use qauth::error::{QAuthError, Result};
use qauth::request::{encode_reference, token_reference, HybridRequestProof, RequestInput};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use url::Url;
use zeroize::Zeroizing;

const MAX_MESSAGE: usize = 131_072;
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    PublicKeys,
    Pkce,
    CodeExchange {
        tenant: String,
        issuer: String,
        endpoint: String,
        code: String,
        verifier: String,
        application_id: String,
        redirect_uri: String,
    },
    Refresh {
        tenant: String,
        issuer: String,
        endpoint: String,
        refresh_token: String,
        application_id: String,
    },
    Logout {
        tenant: String,
        issuer: String,
        endpoint: String,
        refresh_token: String,
        application_id: String,
    },
    EnrollmentProof {
        tenant: String,
        issuer: String,
        application_id: String,
    },
    ResourceHeaders {
        token: String,
        method: String,
        target: String,
        body_base64: Option<String>,
        /// Experimental compact presentation: token reference and client key
        /// ID instead of the full token and public keys. The server answers
        /// token_required / client_key_required when it holds neither.
        #[serde(default)]
        compact: bool,
    },
}

fn invalid() -> QAuthError {
    QAuthError::InvalidProof
}
fn keys_json(keys: &IssuerSigningKeys) -> Value {
    json!({"ed25519":URL_SAFE_NO_PAD.encode(keys.ed25519.public_key_bytes()),
        "mldsa65":URL_SAFE_NO_PAD.encode(keys.mldsa.public_key_bytes())})
}
fn session(
    keys: &IssuerSigningKeys,
    tenant: &str,
    issuer: &str,
    endpoint: &str,
    secret: String,
    application_id: String,
    operation: SessionOperation,
) -> Result<Value> {
    let secret = Zeroizing::new(secret);
    let request = SessionRequest {
        refresh_token: &secret,
        application_id: &application_id,
    };
    let proof = create_session_proof(keys, tenant, issuer, endpoint, &request, operation)?;
    let kind = match operation {
        SessionOperation::Refresh => "refresh_token",
        SessionOperation::Logout => "logout",
    };
    Ok(
        json!({"grant_type":kind,"refresh_token":secret.as_str(),"application_id":application_id,
        "client":keys_json(keys),"proof":proof}),
    )
}
fn execute(keys: &IssuerSigningKeys, persistent: bool, cmd: Command) -> Result<Value> {
    match cmd {
        Command::PublicKeys => Ok(
            json!({"profile":"qauth-v3-experimental","key_id":hex::encode(keys.key_id()),"client":keys_json(keys),"persistent":persistent}),
        ),
        Command::EnrollmentProof {
            tenant,
            issuer,
            application_id,
        } => Ok(json!({
            "proof": create_enrollment_proof(keys, &tenant, &issuer, &application_id)?,
            "client": keys_json(keys),
        })),
        Command::Pkce => {
            let verifier = generate_pkce_verifier()?;
            Ok(json!({"verifier":verifier.as_str(),"challenge":pkce_s256(&verifier)?}))
        },
        Command::CodeExchange {
            tenant,
            issuer,
            endpoint,
            code,
            verifier,
            application_id,
            redirect_uri,
        } => {
            let code = Zeroizing::new(code);
            let verifier = Zeroizing::new(verifier);
            let req = CodeExchange {
                code: &code,
                verifier: &verifier,
                application_id: &application_id,
                redirect_uri: &redirect_uri,
            };
            let proof = create_code_exchange_proof(keys, &tenant, &issuer, &endpoint, &req)?;
            Ok(
                json!({"grant_type":"authorization_code","code":code.as_str(),"verifier":verifier.as_str(),
                "application_id":application_id,"redirect_uri":redirect_uri,"client":keys_json(keys),"proof":proof}),
            )
        },
        Command::Refresh {
            tenant,
            issuer,
            endpoint,
            refresh_token,
            application_id,
        } => session(
            keys,
            &tenant,
            &issuer,
            &endpoint,
            refresh_token,
            application_id,
            SessionOperation::Refresh,
        ),
        Command::Logout {
            tenant,
            issuer,
            endpoint,
            refresh_token,
            application_id,
        } => session(
            keys,
            &tenant,
            &issuer,
            &endpoint,
            refresh_token,
            application_id,
            SessionOperation::Logout,
        ),
        Command::ResourceHeaders {
            token,
            method,
            target,
            body_base64,
            compact,
        } => {
            let token = Zeroizing::new(token);
            let url = Url::parse(&target).map_err(|_| invalid())?;
            if url.scheme() != "https"
                || url.host_str().is_none()
                || url.fragment().is_some()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.as_str() != target
                || token.len() > 96_000
            {
                return Err(invalid());
            }
            let body = match body_base64 {
                None => None,
                Some(value) => {
                    let bytes = URL_SAFE_NO_PAD
                        .decode(value.as_bytes())
                        .map_err(|_| invalid())?;
                    if URL_SAFE_NO_PAD.encode(&bytes) != value || bytes.len() > 65_536 {
                        return Err(invalid());
                    }
                    Some(Zeroizing::new(bytes))
                },
            };
            let req = RequestInput {
                method: &method,
                target: &target,
                body: body.as_ref().map(|b| b.as_slice()),
            };
            let proof = HybridRequestProof::create(keys, &token, &req)?.encode();
            if compact {
                return Ok(json!({
                    "Authorization": format!("QAuth-Ref {}", encode_reference(&token_reference(&token))),
                    "X-QAuth-Proof": proof,
                    "X-QAuth-Client-Key-Id": encode_reference(&keys.key_id())}));
            }
            Ok(
                json!({"Authorization":format!("QAuth {}",token.as_str()),"X-QAuth-Proof":proof,
                "X-QAuth-Ed25519":URL_SAFE_NO_PAD.encode(keys.ed25519.public_key_bytes()),
                "X-QAuth-MLDSA65":URL_SAFE_NO_PAD.encode(keys.mldsa.public_key_bytes())}),
            )
        },
    }
}

/// Client identity: ephemeral (default) or persistent and sealed
/// (`QAUTH_CLIENT_KEY_FILE`, wrapped by `QAUTH_CLIENT_KEK_FILE` or, with the
/// `os-keychain` feature, `QAUTH_CLIENT_KEY_BACKEND=os-keychain`). Any failure
/// to open a configured identity is fatal: never a silent ephemeral fallback.
fn identity() -> std::result::Result<(IssuerSigningKeys, bool), String> {
    let Ok(path) = std::env::var("QAUTH_CLIENT_KEY_FILE") else {
        return Ok((IssuerSigningKeys::generate(), false));
    };
    let profile = std::env::var("QAUTH_CLIENT_PROFILE").unwrap_or_else(|_| "default".into());
    let now = chrono::Utc::now().timestamp();
    let backend = std::env::var("QAUTH_CLIENT_KEY_BACKEND").unwrap_or_else(|_| "kek-file".into());
    let opened = match backend.as_str() {
        "kek-file" => {
            let kek_path = std::env::var("QAUTH_CLIENT_KEK_FILE")
                .map_err(|_| "QAUTH_CLIENT_KEK_FILE is required".to_string())?;
            let kek = qauth::keystore::SoftwareKek::from_file(&kek_path)
                .map_err(|_| "client KEK unreadable or not 0600".to_string())?;
            qauth::client_identity::load_or_create(&path, &profile, now, &kek)
        },
        #[cfg(feature = "os-keychain")]
        "os-keychain" => {
            let kek = qauth::client_identity::OsKeychainKek::for_profile(&profile)
                .map_err(|e| e.to_string())?;
            qauth::client_identity::load_or_create(&path, &profile, now, &kek)
        },
        _ => return Err("unsupported QAUTH_CLIENT_KEY_BACKEND".into()),
    };
    opened
        .map(|(keys, _)| (keys, true))
        .map_err(|e| e.to_string())
}

fn main() -> io::Result<()> {
    let (keys, persistent) = match identity() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("qauth-client-v3: {e}");
            std::process::exit(1);
        },
    };
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    loop {
        let mut line = Zeroizing::new(Vec::new());
        let count = (&mut input)
            .take((MAX_MESSAGE + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if count == 0 {
            break;
        }
        if count > MAX_MESSAGE || !line.ends_with(b"\n") {
            break;
        }
        let result = serde_json::from_slice::<Command>(&line)
            .map_err(|_| invalid())
            .and_then(|cmd| execute(&keys, persistent, cmd));
        let response = match result {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(_) => json!({"ok":false,"error":"invalid_request"}),
        };
        serde_json::to_writer(&mut output, &response).map_err(io::Error::other)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}
