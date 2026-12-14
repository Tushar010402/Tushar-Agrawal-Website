//! Operator CLI for QAuth registration, key enrollment and withdrawal.
//!
//! Usage: `qauth-admin <command>` with one JSON object on stdin. Commands:
//!
//! | command              | JSON fields (besides `tenant`, `issuer`)                       |
//! |----------------------|-----------------------------------------------------------------|
//! | `create-scope`       | none                                                            |
//! | `create-subject`     | `subject` (UTF-8 identifier mapped by the identity adapter)     |
//! | `create-oidc-subject`| `oidc_issuer`, `oidc_subject` (registers `oidc:<sha256>`)       |
//! | `publish-policy`     | `policy_ref`, `document` (JSON object; validated, stored inactive)|
//! | `activate-policy`    | `policy_ref`, `version`, `document_sha256` (activate / roll back)|
//! | `list-policies`      | none                                                            |
//! | `get-policy`         | `policy_ref`, `version`                                         |
//! | `restore-fence`      | `restore_point` (Unix s), `revoke_all_grants` (DR, see RUNBOOK)   |
//! | `audit-verify`       | none (QAUTH_AUDITOR_DATABASE_URL; exit 1 when the chain breaks) |
//! | `audit-export`       | `after_event_id`, `limit` (auditor login)                       |
//! | `withdraw-consent`   | `subject` or `oidc_issuer`+`oidc_subject`, `application_id`,    |
//! |                      | `audience`, `policy_ref` (also revokes those grants)            |
//! | `create-application` | `application_id`                                                |
//! | `add-redirect`       | `application_id`, `redirect_uri`, `audience`, `policy_ref`      |
//! | `enroll-key`         | `application_id`, `client` {`ed25519`,`mldsa65`}, `proof`       |
//! | `withdraw`           | `kind` (scope, subject, client, application, redirect,          |
//! |                      | client_key, grant) and that kind's identifying fields           |
//!
//! `enroll-key` input is what the native client's `enrollment_proof`
//! operation returns, plus tenant/issuer/application_id. The proof is checked
//! here (both signatures, purpose, scope and application) and its nonce is
//! consumed by the database, so it is single use.
//!
//! Environment: `QAUTH_ADMIN_DATABASE_URL` (required; connect as a login role
//! whose only membership is `qauth_admin_runtime`; verified TLS is mandatory)
//! and `QAUTH_DEV_DB_NO_TLS=1` for disposable loopback fixtures only. Every
//! change is recorded in `qauth_security.audit_events` with the database login
//! as actor. There is deliberately no network administration endpoint.
use std::io::Read;

use qauth::admin::{parse_client_public_keys, AdminService, Withdrawal};
use qauth::error::QAuthError;
use qauth::postgres_state::connect_authoritative;
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientKeys {
    ed25519: String,
    mldsa65: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Input {
    #[serde(default)]
    tenant: String,
    #[serde(default)]
    issuer: String,
    kind: Option<String>,
    subject: Option<String>,
    oidc_issuer: Option<String>,
    oidc_subject: Option<String>,
    key_id: Option<String>,
    application_id: Option<String>,
    redirect_uri: Option<String>,
    audience: Option<String>,
    policy_ref: Option<String>,
    grant_id: Option<String>,
    client: Option<ClientKeys>,
    proof: Option<String>,
    document: Option<serde_json::Value>,
    version: Option<i32>,
    document_sha256: Option<String>,
    restore_point: Option<i64>,
    revoke_all_grants: Option<bool>,
    after_event_id: Option<i64>,
    limit: Option<i32>,
}

fn need(v: &Option<String>, name: &str) -> Result<String, String> {
    v.clone().ok_or_else(|| format!("missing field: {name}"))
}

fn key_id(v: &Option<String>) -> Result<[u8; 32], String> {
    let bytes = hex::decode(need(v, "key_id")?).map_err(|_| "key_id must be hex".to_string())?;
    bytes
        .try_into()
        .map_err(|_| "key_id must be 32 bytes".to_string())
}

fn describe(e: QAuthError) -> String {
    match e {
        QAuthError::InvalidInput(m) => m,
        QAuthError::InvalidProof => "invalid client keys or enrollment proof".into(),
        _ => "operation failed".into(),
    }
}

fn run(command: &str, input: Input) -> Result<serde_json::Value, String> {
    let dev = std::env::var("QAUTH_DEV_DB_NO_TLS").ok().as_deref() == Some("1");
    // Audit commands use a separate, read-only auditor login.
    if command == "audit-verify" || command == "audit-export" {
        let url = Zeroizing::new(
            std::env::var("QAUTH_AUDITOR_DATABASE_URL")
                .map_err(|_| "QAUTH_AUDITOR_DATABASE_URL is not set".to_string())?,
        );
        let mut db =
            connect_authoritative(&url, dev).map_err(|_| "database unavailable".to_string())?;
        return if command == "audit-verify" {
            let s = qauth::admin::audit_verify(&mut db).map_err(describe)?;
            Ok(
                json!({"ok": s.first_bad_event_id.is_none(), "intact": s.first_bad_event_id.is_none(),
                "first_bad_event_id": s.first_bad_event_id, "events": s.events,
                "head_event_id": s.head_event_id, "head_sha256": s.head_sha256}),
            )
        } else {
            let events = qauth::admin::audit_export(
                &mut db,
                input.after_event_id.unwrap_or(0),
                input.limit.unwrap_or(1000),
            )
            .map_err(describe)?;
            Ok(json!({"ok": true, "events": events}))
        };
    }
    let url = Zeroizing::new(
        std::env::var("QAUTH_ADMIN_DATABASE_URL")
            .map_err(|_| "QAUTH_ADMIN_DATABASE_URL is not set".to_string())?,
    );
    let mut db =
        connect_authoritative(&url, dev).map_err(|_| "database unavailable".to_string())?;
    if input.tenant.is_empty() || input.issuer.is_empty() {
        return Err("tenant and issuer are required".into());
    }
    let mut admin = AdminService::new(&mut db, &input.tenant, &input.issuer);
    match command {
        "create-scope" => admin.create_scope().map_err(describe)?,
        "create-subject" => admin
            .create_subject(need(&input.subject, "subject")?.as_bytes())
            .map_err(describe)?,
        "create-oidc-subject" => {
            let subject = qauth::admin::oidc_subject(
                &need(&input.oidc_issuer, "oidc_issuer")?,
                &need(&input.oidc_subject, "oidc_subject")?,
            );
            admin.create_subject(subject.as_bytes()).map_err(describe)?;
            return Ok(json!({"ok": true, "subject": subject}));
        },
        "withdraw-consent" => {
            let subject = match (&input.oidc_issuer, &input.oidc_subject) {
                (Some(i), Some(s)) => qauth::admin::oidc_subject(i, s),
                _ => need(&input.subject, "subject")?,
            };
            admin
                .withdraw_consent(
                    subject.as_bytes(),
                    &need(&input.application_id, "application_id")?,
                    &need(&input.audience, "audience")?,
                    &need(&input.policy_ref, "policy_ref")?,
                )
                .map_err(describe)?;
        },
        "publish-policy" => {
            let document = input.document.as_ref().ok_or("missing field: document")?;
            if !document.is_object() {
                return Err("document must be a JSON object".into());
            }
            let text =
                serde_json::to_string(document).map_err(|_| "invalid document".to_string())?;
            let (version, digest) = admin
                .publish_policy(&need(&input.policy_ref, "policy_ref")?, &text)
                .map_err(describe)?;
            return Ok(
                json!({"ok": true, "version": version, "document_sha256": digest, "active": false}),
            );
        },
        "activate-policy" => admin
            .activate_policy(
                &need(&input.policy_ref, "policy_ref")?,
                input.version.ok_or("missing field: version")?,
                &need(&input.document_sha256, "document_sha256")?,
            )
            .map_err(describe)?,
        "list-policies" => {
            return Ok(json!({"ok": true, "policies": admin.list_policies().map_err(describe)?}));
        },
        "get-policy" => {
            let (document, digest) = admin
                .get_policy(
                    &need(&input.policy_ref, "policy_ref")?,
                    input.version.ok_or("missing field: version")?,
                )
                .map_err(describe)?;
            let document: serde_json::Value = serde_json::from_str(&document)
                .map_err(|_| "stored document is not JSON".to_string())?;
            return Ok(json!({"ok": true, "document": document, "document_sha256": digest}));
        },
        "restore-fence" => {
            let revoked = admin
                .restore_fence(
                    input.restore_point.ok_or("missing field: restore_point")?,
                    input
                        .revoke_all_grants
                        .ok_or("missing field: revoke_all_grants")?,
                )
                .map_err(describe)?;
            return Ok(json!({"ok": true, "revoked_grants": revoked}));
        },
        "create-application" => admin
            .create_application(&need(&input.application_id, "application_id")?)
            .map_err(describe)?,
        "add-redirect" => admin
            .add_redirect(
                &need(&input.application_id, "application_id")?,
                &need(&input.redirect_uri, "redirect_uri")?,
                &need(&input.audience, "audience")?,
                &need(&input.policy_ref, "policy_ref")?,
            )
            .map_err(describe)?,
        "enroll-key" => {
            let client = input.client.as_ref().ok_or("missing field: client")?;
            let keys =
                parse_client_public_keys(&client.ed25519, &client.mldsa65).map_err(describe)?;
            let id = admin
                .enroll_client_key(
                    &need(&input.application_id, "application_id")?,
                    &keys,
                    &need(&input.proof, "proof")?,
                )
                .map_err(describe)?;
            return Ok(json!({"ok": true, "key_id": hex::encode(id)}));
        },
        "withdraw" => {
            let kind = need(&input.kind, "kind")?;
            let subject;
            let application;
            let redirect;
            let audience;
            let policy;
            let grant;
            let target = match kind.as_str() {
                "scope" => Withdrawal::Scope,
                "subject" => {
                    subject = need(&input.subject, "subject")?;
                    Withdrawal::Subject(subject.as_bytes())
                },
                "client" => Withdrawal::Client(key_id(&input.key_id)?),
                "client_key" => Withdrawal::ClientKey(key_id(&input.key_id)?),
                "application" => {
                    application = need(&input.application_id, "application_id")?;
                    Withdrawal::Application(&application)
                },
                "redirect" => {
                    application = need(&input.application_id, "application_id")?;
                    redirect = need(&input.redirect_uri, "redirect_uri")?;
                    audience = need(&input.audience, "audience")?;
                    policy = need(&input.policy_ref, "policy_ref")?;
                    Withdrawal::Redirect {
                        application_id: &application,
                        redirect_uri: &redirect,
                        audience: &audience,
                        policy_ref: &policy,
                    }
                },
                "grant" => {
                    grant = need(&input.grant_id, "grant_id")?;
                    Withdrawal::Grant(&grant)
                },
                _ => return Err("unknown withdrawal kind".into()),
            };
            admin.withdraw(&target).map_err(describe)?;
        },
        _ => return Err("unknown command".into()),
    }
    Ok(json!({"ok": true}))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = (|| {
        if args.len() != 2 {
            return Err("usage: qauth-admin <command> < input.json".to_string());
        }
        let mut raw = Zeroizing::new(Vec::new());
        std::io::stdin()
            .take(262_145)
            .read_to_end(&mut raw)
            .map_err(|_| "cannot read stdin".to_string())?;
        if raw.len() > 262_144 {
            return Err("input too large".into());
        }
        // Audit commands are not scope-bound and may have empty input.
        let input: Input = if raw.iter().all(u8::is_ascii_whitespace)
            && (args[1] == "audit-verify" || args[1] == "audit-export")
        {
            Input::default()
        } else {
            serde_json::from_slice(&raw).map_err(|_| "invalid JSON input".to_string())?
        };
        run(&args[1], input)
    })();
    match result {
        Ok(v) => {
            println!("{v}");
            // A broken audit chain is a failure for schedulers and monitors.
            if v["ok"] == serde_json::Value::Bool(false) {
                std::process::exit(1);
            }
        },
        Err(message) => {
            println!("{}", json!({"ok": false, "error": message}));
            std::process::exit(1);
        },
    }
}
