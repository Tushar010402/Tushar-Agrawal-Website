//! TEST-ONLY mock OpenID Connect provider for the disposable fixture.
//!
//! It stands in for an external IdP (Keycloak in the reference setup) so the
//! adapter's browser flow can be exercised without network services. It is
//! part of `qauth-dev-tools`, requires `QAUTH_DEV_TOOLS=1`, binds loopback
//! only and must never be deployed. It authenticates nobody: every
//! authorization request is answered for the configured synthetic subject.
//! The adapter has no knowledge of this tool and no bypass for it; it
//! verifies these tokens exactly as it would a real provider's.
//!
//! Behaviour follows the authorization-code flow: exact client ID and
//! redirect URI, PKCE S256 required, single-use codes, client authentication
//! (`client_secret_basic` or `client_secret_post`), EdDSA-signed ID tokens
//! with nonce, auth_time, acr and at_hash. `POST /test/mode` switches to a
//! deliberately faulty behaviour for negative tests.
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
    Form, Json, Router,
};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use chrono::{Duration, Utc};
use openidconnect::core::{
    CoreEdDsaPrivateSigningKey, CoreIdToken, CoreIdTokenClaims, CoreJwsSigningAlgorithm,
};
use openidconnect::{
    AccessToken, Audience, AuthenticationContextClass, EmptyAdditionalClaims, IssuerUrl,
    JsonWebKeyId, Nonce, PrivateSigningKey, StandardClaims, SubjectIdentifier,
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

struct Pending {
    nonce: String,
    challenge: String,
    redirect: String,
}

struct Mock {
    issuer: String,
    client_id: String,
    client_secret: String,
    redirect: String,
    subject: String,
    key: CoreEdDsaPrivateSigningKey,
    other_key: CoreEdDsaPrivateSigningKey,
    codes: Mutex<HashMap<String, Pending>>,
    mode: Mutex<String>,
}

fn ed25519_pem(seed: &[u8; 32]) -> String {
    // PKCS#8 v1 wrapper for an Ed25519 private key (RFC 8410).
    let mut der = hex::decode("302e020100300506032b657004220420").expect("static");
    der.extend_from_slice(seed);
    format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(der)
    )
}

fn random_token() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

fn bad(msg: &'static str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))).into_response()
}

async fn discovery(State(m): State<Arc<Mock>>) -> Response {
    Json(json!({
        "issuer": m.issuer,
        "authorization_endpoint": format!("{}/protocol/openid-connect/auth", m.issuer),
        "token_endpoint": format!("{}/protocol/openid-connect/token", m.issuer),
        "jwks_uri": format!("{}/protocol/openid-connect/certs", m.issuer),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["EdDSA"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
        "scopes_supported": ["openid"],
    }))
    .into_response()
}

async fn jwks(State(m): State<Arc<Mock>>) -> Response {
    Json(json!({ "keys": [m.key.as_verification_key()] })).into_response()
}

#[derive(Deserialize)]
struct AuthQuery {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    scope: String,
    state: String,
    nonce: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
}

async fn authorize(State(m): State<Arc<Mock>>, Query(q): Query<AuthQuery>) -> Response {
    if q.client_id != m.client_id || q.redirect_uri != m.redirect {
        return bad("unauthorized_client");
    }
    if q.response_type != "code" || !q.scope.split(' ').any(|s| s == "openid") {
        return bad("invalid_request");
    }
    let (Some(nonce), Some(challenge)) = (q.nonce, q.code_challenge) else {
        return bad("invalid_request");
    };
    if q.code_challenge_method.as_deref() != Some("S256") {
        return bad("invalid_request");
    }
    let mut url = url::Url::parse(&m.redirect).expect("validated at start");
    if m.mode
        .lock()
        .map(|g| g.as_str() == "deny_login")
        .unwrap_or(false)
    {
        url.query_pairs_mut()
            .append_pair("error", "access_denied")
            .append_pair("state", &q.state);
        return Redirect::to(url.as_str()).into_response();
    }
    let code = random_token();
    m.codes.lock().expect("lock").insert(
        code.clone(),
        Pending {
            nonce,
            challenge,
            redirect: q.redirect_uri,
        },
    );
    url.query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &q.state)
        .append_pair("iss", &m.issuer);
    Redirect::to(url.as_str()).into_response()
}

#[derive(Deserialize)]
struct TokenForm {
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: String,
    client_id: Option<String>,
    client_secret: Option<String>,
}

fn client_authenticated(m: &Mock, headers: &HeaderMap, form: &TokenForm) -> bool {
    if let Some(v) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let Some(b64) = v.strip_prefix("Basic ") else {
            return false;
        };
        let Ok(raw) = STANDARD.decode(b64) else {
            return false;
        };
        let Ok(text) = String::from_utf8(raw) else {
            return false;
        };
        let Some((id, secret)) = text.split_once(':') else {
            return false;
        };
        let decode = |s: &str| {
            url::form_urlencoded::parse(format!("x={s}").as_bytes())
                .next()
                .map(|(_, v)| v.into_owned())
        };
        return decode(id).as_deref() == Some(m.client_id.as_str())
            && decode(secret).as_deref() == Some(m.client_secret.as_str());
    }
    form.client_id.as_deref() == Some(m.client_id.as_str())
        && form.client_secret.as_deref() == Some(m.client_secret.as_str())
}

async fn token(
    State(m): State<Arc<Mock>>,
    headers: HeaderMap,
    Form(form): Form<TokenForm>,
) -> Response {
    if !client_authenticated(&m, &headers, &form) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid_client"})),
        )
            .into_response();
    }
    if form.grant_type != "authorization_code" {
        return bad("unsupported_grant_type");
    }
    // Single use: removed whether or not the rest succeeds.
    let Some(pending) = m.codes.lock().expect("lock").remove(&form.code) else {
        return bad("invalid_grant");
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(form.code_verifier.as_bytes()));
    if pending.redirect != form.redirect_uri || challenge != pending.challenge {
        return bad("invalid_grant");
    }
    let mode = m.mode.lock().map(|g| g.clone()).unwrap_or_default();
    let now = Utc::now();
    let (iat, exp) = if mode == "expired" {
        (now - Duration::minutes(20), now - Duration::minutes(10))
    } else {
        (now, now + Duration::minutes(5))
    };
    let issuer = if mode == "wrong_issuer" {
        "https://evil.example/realms/qauth-dev".to_owned()
    } else {
        m.issuer.clone()
    };
    let audience = if mode == "wrong_audience" {
        "someone-else".to_owned()
    } else {
        m.client_id.clone()
    };
    let nonce = if mode == "wrong_nonce" {
        "not-the-transaction-nonce".to_owned()
    } else {
        pending.nonce
    };
    let access = AccessToken::new(random_token());
    let claims = CoreIdTokenClaims::new(
        IssuerUrl::new(issuer).expect("static"),
        vec![Audience::new(audience)],
        exp,
        iat,
        StandardClaims::new(SubjectIdentifier::new(m.subject.clone())),
        EmptyAdditionalClaims {},
    )
    .set_nonce(Some(Nonce::new(nonce)))
    .set_auth_time(Some(iat))
    .set_auth_context_ref(Some(AuthenticationContextClass::new(
        "urn:qauth:dev:loa2".into(),
    )));
    let signer = if mode == "bad_signature" {
        &m.other_key
    } else {
        &m.key
    };
    let id_token = match CoreIdToken::new(
        claims,
        signer,
        CoreJwsSigningAlgorithm::EdDsa,
        Some(&access),
        None,
    ) {
        Ok(t) => t,
        Err(_) => return bad("server_error"),
    };
    let mut body = json!({
        "access_token": access.secret(),
        "token_type": "Bearer",
        "expires_in": 300,
    });
    if mode != "no_id_token" {
        body["id_token"] = json!(id_token.to_string());
    }
    let mut r = Json(body).into_response();
    r.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().expect("static"));
    r
}

async fn set_mode(State(m): State<Arc<Mock>>, body: String) -> Response {
    const MODES: [&str; 8] = [
        "normal",
        "deny_login",
        "expired",
        "wrong_issuer",
        "wrong_audience",
        "wrong_nonce",
        "bad_signature",
        "no_id_token",
    ];
    let mode = body.trim();
    if !MODES.contains(&mode) {
        return bad("unknown mode");
    }
    *m.mode.lock().expect("lock") = mode.to_owned();
    StatusCode::NO_CONTENT.into_response()
}

fn required(name: &str) -> Result<String, Box<dyn std::error::Error>> {
    std::env::var(name).map_err(|_| format!("{name} is required").into())
}

/// Run the mock provider until interrupted. `bind` must be loopback.
pub fn run(bind: &str) -> Result<(), Box<dyn std::error::Error>> {
    let addr: SocketAddr = bind.parse()?;
    if !addr.ip().is_loopback() {
        return Err("mock provider binds loopback only".into());
    }
    let issuer = required("QAUTH_DEV_OIDC_ISSUER")?;
    let issuer_url = url::Url::parse(&issuer)?;
    if issuer_url.scheme() != "http"
        || !issuer_url
            .host_str()
            .map(|h| h == "127.0.0.1")
            .unwrap_or(false)
        || issuer.ends_with('/')
    {
        return Err(
            "mock issuer must be http://127.0.0.1:<port>/<path> without trailing slash".into(),
        );
    }
    let redirect = required("QAUTH_DEV_OIDC_REDIRECT")?;
    url::Url::parse(&redirect)?;
    let path = issuer_url.path().to_owned();
    let mock = Arc::new(Mock {
        issuer,
        client_id: required("QAUTH_DEV_OIDC_CLIENT_ID")?,
        client_secret: required("QAUTH_DEV_OIDC_CLIENT_SECRET")?,
        redirect,
        subject: required("QAUTH_DEV_OIDC_SUBJECT")?,
        key: CoreEdDsaPrivateSigningKey::from_ed25519_pem(
            &ed25519_pem(&rand::random()),
            Some(JsonWebKeyId::new("dev-1".into())),
        )?,
        other_key: CoreEdDsaPrivateSigningKey::from_ed25519_pem(
            &ed25519_pem(&rand::random()),
            Some(JsonWebKeyId::new("dev-1".into())),
        )?,
        codes: Mutex::new(HashMap::new()),
        mode: Mutex::new("normal".into()),
    });
    let app = Router::new()
        .route(
            &format!("{path}/.well-known/openid-configuration"),
            get(discovery),
        )
        .route(&format!("{path}/protocol/openid-connect/certs"), get(jwks))
        .route(
            &format!("{path}/protocol/openid-connect/auth"),
            get(authorize),
        )
        .route(
            &format!("{path}/protocol/openid-connect/token"),
            post(token),
        )
        .route("/test/mode", post(set_mode))
        .with_state(mock);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        axum::serve(listener, app)
            .with_graceful_shutdown(qauth::http_support::shutdown_signal())
            .await
    })?;
    Ok(())
}
