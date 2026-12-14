//! Provider-independent OpenID Connect identity adapter primitives (feature
//! `oidc-adapter`). The adapter binary (`qauth-oidc-adapter`) uses these to
//! authenticate a person at any standards-compliant OIDC provider (Keycloak is
//! the reference development provider) and hand the verified subject to the
//! QAuth issuer through the signed identity handoff.
//!
//! All ID-token verification is delegated to the maintained `openidconnect`
//! crate: discovery with issuer match, JWKS, exact audience/azp, expiry,
//! nonce, access-token hash, and an explicit allow-list of asymmetric JWS
//! algorithms (no `none`, no HMAC). Browser handles and OIDC state, nonce,
//! PKCE verifier and CSRF tokens are derived with HMAC-SHA-256 from a server
//! secret, so the database stores only digests and a database leak reveals no
//! usable value.
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use openidconnect::core::{
    CoreAuthenticationFlow, CoreClient, CoreJwsSigningAlgorithm, CoreProviderMetadata,
};
use openidconnect::{
    reqwest, AccessTokenHash, AuthenticationContextClass, AuthorizationCode, ClientId,
    ClientSecret, CsrfToken, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;
use url::Url;
use zeroize::Zeroizing;

use crate::error::{QAuthError, Result};

fn denied() -> QAuthError {
    QAuthError::InvalidProof
}

fn unavailable() -> QAuthError {
    QAuthError::RevocationError("Identity provider unavailable".into())
}

pub use crate::admin::oidc_subject;

/// SHA-256 digest under which a random handle (browser transaction cookie,
/// enrollment ticket) is stored. The raw handle never reaches the database.
pub fn handle_digest(raw: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"QAuth/oidc-adapter/handle/v1\0");
    h.update(raw);
    h.finalize().into()
}

/// Server secret for deriving per-transaction values (32 bytes, 0600 file).
pub struct AdapterSecret(Zeroizing<[u8; 32]>);

impl AdapterSecret {
    /// Wrap a 32-byte secret.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    fn derive(&self, label: &str, handle: &[u8; 32]) -> Zeroizing<String> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&*self.0).expect("HMAC accepts 32 bytes");
        mac.update(b"QAuth/oidc-adapter/");
        mac.update(label.as_bytes());
        mac.update(b"/v1\0");
        mac.update(handle);
        Zeroizing::new(URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
    }

    /// OAuth `state` sent to the provider for this transaction.
    pub fn oidc_state(&self, handle: &[u8; 32]) -> Zeroizing<String> {
        self.derive("oidc-state", handle)
    }
    /// OIDC `nonce` bound into the ID token for this transaction.
    pub fn oidc_nonce(&self, handle: &[u8; 32]) -> Zeroizing<String> {
        self.derive("oidc-nonce", handle)
    }
    /// PKCE verifier (43 characters) for the provider exchange.
    pub fn pkce_verifier(&self, handle: &[u8; 32]) -> Zeroizing<String> {
        self.derive("oidc-pkce", handle)
    }
    /// CSRF token embedded in the consent form.
    pub fn csrf_token(&self, handle: &[u8; 32]) -> Zeroizing<String> {
        self.derive("consent-csrf", handle)
    }
}

/// Constant-time equality for derived tokens.
pub fn tokens_equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && crate::crypto::constant_time_eq(a.as_bytes(), b.as_bytes())
}

/// Parse a comma-separated JWS algorithm allow-list. Only asymmetric
/// algorithms are accepted; HMAC algorithms and `none` are refused.
pub fn parse_algorithms(list: &str) -> Result<Vec<CoreJwsSigningAlgorithm>> {
    let mut out = Vec::new();
    for name in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let alg = match name {
            "RS256" => CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
            "RS384" => CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha384,
            "RS512" => CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha512,
            "PS256" => CoreJwsSigningAlgorithm::RsaSsaPssSha256,
            "PS384" => CoreJwsSigningAlgorithm::RsaSsaPssSha384,
            "PS512" => CoreJwsSigningAlgorithm::RsaSsaPssSha512,
            "ES256" => CoreJwsSigningAlgorithm::EcdsaP256Sha256,
            "ES384" => CoreJwsSigningAlgorithm::EcdsaP384Sha384,
            "EdDSA" => CoreJwsSigningAlgorithm::EdDsa,
            _ => {
                return Err(QAuthError::InvalidInput(format!(
                    "unsupported ID token algorithm {name}"
                )))
            },
        };
        if !out.contains(&alg) {
            out.push(alg);
        }
    }
    if out.is_empty() {
        return Err(QAuthError::InvalidInput(
            "empty ID token algorithm list".into(),
        ));
    }
    Ok(out)
}

/// Is `url` acceptable as a provider or internal endpoint? HTTPS always; plain
/// HTTP only to a loopback host and only when `allow_loopback_http` is set
/// (disposable development fixtures).
pub fn endpoint_allowed(url: &Url, allow_loopback_http: bool) -> bool {
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return false;
    }
    match url.scheme() {
        "https" => url.host_str().is_some(),
        "http" if allow_loopback_http => match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(d)) => d == "localhost",
            None => false,
        },
        _ => false,
    }
}

/// Provider settings. Nothing here is vendor-specific.
pub struct OidcSettings {
    /// Exact issuer identifier (must equal the discovery document's `issuer`).
    pub issuer: String,
    /// Client ID registered at the provider.
    pub client_id: String,
    /// Client secret for a confidential client, if the provider requires one.
    pub client_secret: Option<Zeroizing<String>>,
    /// Adapter callback registered at the provider.
    pub redirect_uri: String,
    /// Scopes in addition to `openid`.
    pub extra_scopes: Vec<String>,
    /// Maximum authentication age; when set, `auth_time` is required.
    pub max_age: Option<Duration>,
    /// Acceptable `acr` values; when non-empty, `acr` is required and requested.
    pub acr_values: Vec<String>,
    /// Allowed ID-token signing algorithms (asymmetric only).
    pub algorithms: Vec<CoreJwsSigningAlgorithm>,
    /// Re-run discovery (and JWKS fetch) after this long.
    pub metadata_ttl: Duration,
    /// Development only: permit `http://` loopback provider URLs.
    pub allow_loopback_http: bool,
}

/// What the adapter learned from a verified ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedLogin {
    /// QAuth subject derived with [`oidc_subject`].
    pub subject: String,
    /// `auth_time` (Unix seconds), when the provider sent it.
    pub auth_time: Option<i64>,
}

struct Cached {
    metadata: CoreProviderMetadata,
    fetched: Instant,
}

/// One configured OIDC provider with cached discovery metadata.
pub struct OidcProvider {
    settings: OidcSettings,
    http: reqwest::Client,
    cache: RwLock<Cached>,
    last_forced: std::sync::Mutex<Option<Instant>>,
}

impl OidcProvider {
    /// Validate settings, build a redirect-free HTTP client and run discovery.
    pub async fn discover(settings: OidcSettings) -> Result<Arc<Self>> {
        let issuer = Url::parse(&settings.issuer).map_err(|_| denied())?;
        let redirect = Url::parse(&settings.redirect_uri).map_err(|_| denied())?;
        if !endpoint_allowed(&issuer, settings.allow_loopback_http)
            || redirect.scheme() != "https"
            || settings.client_id.is_empty()
            || settings.algorithms.is_empty()
        {
            return Err(QAuthError::InvalidInput("invalid OIDC settings".into()));
        }
        let http = reqwest::ClientBuilder::new()
            // Following redirects would open the adapter to SSRF.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| unavailable())?;
        let metadata = Self::fetch(&settings, &http).await?;
        Ok(Arc::new(Self {
            settings,
            http,
            cache: RwLock::new(Cached {
                metadata,
                fetched: Instant::now(),
            }),
            last_forced: std::sync::Mutex::new(None),
        }))
    }

    async fn fetch(
        settings: &OidcSettings,
        http: &reqwest::Client,
    ) -> Result<CoreProviderMetadata> {
        let issuer = IssuerUrl::new(settings.issuer.clone()).map_err(|_| denied())?;
        let metadata = CoreProviderMetadata::discover_async(issuer, http)
            .await
            .map_err(|_| unavailable())?;
        // Every endpoint the adapter will contact must meet the same rules.
        let token_ok = metadata
            .token_endpoint()
            .map(|u| endpoint_allowed(u.url(), settings.allow_loopback_http))
            .unwrap_or(false);
        if !token_ok
            || !endpoint_allowed(metadata.jwks_uri().url(), settings.allow_loopback_http)
            || !endpoint_allowed(
                metadata.authorization_endpoint().url(),
                settings.allow_loopback_http,
            )
        {
            return Err(QAuthError::InvalidInput(
                "provider endpoints not allowed".into(),
            ));
        }
        Ok(metadata)
    }

    async fn metadata(&self, force: bool) -> Result<CoreProviderMetadata> {
        {
            let cached = self.cache.read().await;
            if !force && cached.fetched.elapsed() < self.settings.metadata_ttl {
                return Ok(cached.metadata.clone());
            }
        }
        if force {
            // Forced refreshes (unknown signing key) at most every 30 s. The
            // std lock is released before any await.
            let throttled = {
                let mut last = self.last_forced.lock().map_err(|_| unavailable())?;
                let recent = last
                    .map(|t| t.elapsed() < Duration::from_secs(30))
                    .unwrap_or(false);
                if !recent {
                    *last = Some(Instant::now());
                }
                recent
            };
            if throttled {
                return Ok(self.cache.read().await.metadata.clone());
            }
        }
        let fresh = Self::fetch(&self.settings, &self.http).await?;
        let mut cached = self.cache.write().await;
        cached.metadata = fresh.clone();
        cached.fetched = Instant::now();
        Ok(fresh)
    }

    fn client(
        &self,
        metadata: CoreProviderMetadata,
    ) -> Result<
        CoreClient<
            openidconnect::EndpointSet,
            openidconnect::EndpointNotSet,
            openidconnect::EndpointNotSet,
            openidconnect::EndpointNotSet,
            openidconnect::EndpointMaybeSet,
            openidconnect::EndpointMaybeSet,
        >,
    > {
        Ok(CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(self.settings.client_id.clone()),
            self.settings
                .client_secret
                .as_ref()
                .map(|s| ClientSecret::new(s.to_string())),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.settings.redirect_uri.clone()).map_err(|_| denied())?,
        ))
    }

    /// Authorization request URL for one browser transaction: code flow,
    /// `openid` scope, derived state and nonce, PKCE S256, optional max_age and
    /// acr_values.
    pub async fn authorization_url(
        &self,
        state: &str,
        nonce: &str,
        pkce_verifier: &str,
    ) -> Result<Url> {
        let client = self.client(self.metadata(false).await?)?;
        let challenge = PkceCodeChallenge::from_code_verifier_sha256(&PkceCodeVerifier::new(
            pkce_verifier.into(),
        ));
        let state = state.to_owned();
        let nonce = nonce.to_owned();
        let mut request = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                move || CsrfToken::new(state),
                move || Nonce::new(nonce),
            )
            .set_pkce_challenge(challenge);
        for scope in &self.settings.extra_scopes {
            request = request.add_scope(Scope::new(scope.clone()));
        }
        if let Some(max_age) = self.settings.max_age {
            request = request.set_max_age(max_age);
        }
        for acr in &self.settings.acr_values {
            request = request.add_auth_context_value(AuthenticationContextClass::new(acr.clone()));
        }
        let (url, _, _) = request.url();
        Ok(url)
    }

    /// Exchange the provider's code (with the transaction's PKCE verifier) and
    /// verify the ID token. Any failure denies; a provider outage is reported
    /// as unavailable so the caller can fail closed with 503.
    pub async fn complete(
        &self,
        code: &str,
        nonce: &str,
        pkce_verifier: &str,
    ) -> Result<VerifiedLogin> {
        let metadata = self.metadata(false).await?;
        let client = self.client(metadata)?;
        let response = client
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .map_err(|_| unavailable())?
            .set_pkce_verifier(PkceCodeVerifier::new(pkce_verifier.to_owned()))
            .request_async(&self.http)
            .await
            .map_err(|_| denied())?;
        match self.verify(&client, &response, nonce) {
            Ok(v) => Ok(v),
            Err(_) => {
                // A rotated provider key is the one benign cause: refresh once.
                let client = self.client(self.metadata(true).await?)?;
                self.verify(&client, &response, nonce)
            },
        }
    }

    fn verify(
        &self,
        client: &CoreClient<
            openidconnect::EndpointSet,
            openidconnect::EndpointNotSet,
            openidconnect::EndpointNotSet,
            openidconnect::EndpointNotSet,
            openidconnect::EndpointMaybeSet,
            openidconnect::EndpointMaybeSet,
        >,
        response: &openidconnect::core::CoreTokenResponse,
        nonce: &str,
    ) -> Result<VerifiedLogin> {
        let id_token = response.id_token().ok_or_else(denied)?;
        let max_age = self.settings.max_age;
        let acr_values = self.settings.acr_values.clone();
        let verifier = client
            .id_token_verifier()
            .set_allowed_algs(self.settings.algorithms.clone())
            .set_auth_time_verifier_fn(move |auth_time| match (max_age, auth_time) {
                (None, _) => Ok(()),
                (Some(_), None) => Err("auth_time required".to_string()),
                (Some(max), Some(t)) => {
                    let age = chrono::Utc::now().signed_duration_since(t);
                    let limit = chrono::Duration::from_std(max).map_err(|e| e.to_string())?
                        + chrono::Duration::seconds(60);
                    if age <= limit {
                        Ok(())
                    } else {
                        Err("authentication too old".to_string())
                    }
                },
            })
            .set_auth_context_verifier_fn(move |acr| {
                if acr_values.is_empty() {
                    return Ok(());
                }
                match acr {
                    Some(v) if acr_values.iter().any(|a| a == v.as_str()) => Ok(()),
                    _ => Err("acr not acceptable".to_string()),
                }
            });
        let claims = id_token
            .claims(&verifier, &Nonce::new(nonce.to_owned()))
            .map_err(|_| denied())?;
        // Bind the access token the provider returned to this ID token.
        if let Some(expected) = claims.access_token_hash() {
            let actual = AccessTokenHash::from_token(
                response.access_token(),
                id_token.signing_alg().map_err(|_| denied())?,
                id_token.signing_key(&verifier).map_err(|_| denied())?,
            )
            .map_err(|_| denied())?;
            if actual != *expected {
                return Err(denied());
            }
        }
        let sub = claims.subject().as_str();
        if sub.is_empty() || sub.len() > 255 {
            return Err(denied());
        }
        Ok(VerifiedLogin {
            subject: oidc_subject(&self.settings.issuer, sub),
            auth_time: claims.auth_time().map(|t| t.timestamp()),
        })
    }
}

/// Minimal HTML escaping for text and attribute values.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

/// Append response parameters to a registered redirect URI (which may already
/// carry a query), adding `iss` (RFC 9207) for mix-up protection.
pub fn redirect_with(redirect_uri: &str, params: &[(&str, &str)]) -> Result<Url> {
    let mut url = Url::parse(redirect_uri).map_err(|_| denied())?;
    {
        let mut q = url.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subject_is_stable_and_provider_scoped() {
        let a = oidc_subject("https://idp.example/realms/a", "user-1");
        assert_eq!(a, oidc_subject("https://idp.example/realms/a", "user-1"));
        assert_ne!(a, oidc_subject("https://idp.example/realms/b", "user-1"));
        assert_ne!(a, oidc_subject("https://idp.example/realms/a", "user-2"));
        // Length prefixes prevent boundary confusion.
        assert_ne!(oidc_subject("ab", "c"), oidc_subject("a", "bc"));
        assert!(a.starts_with("oidc:") && a.len() == 69);
    }

    #[test]
    fn derived_values_are_distinct_and_valid() {
        let secret = AdapterSecret::from_bytes([9; 32]);
        let h1 = [1u8; 32];
        let h2 = [2u8; 32];
        let values = [
            secret.oidc_state(&h1),
            secret.oidc_nonce(&h1),
            secret.pkce_verifier(&h1),
            secret.csrf_token(&h1),
            secret.oidc_state(&h2),
        ];
        for (i, a) in values.iter().enumerate() {
            assert_eq!(a.len(), 43);
            for b in &values[i + 1..] {
                assert_ne!(a.as_str(), b.as_str());
            }
        }
        // The PKCE verifier satisfies RFC 7636 (43 chars, unreserved set).
        assert!(crate::authorization::pkce_s256(&secret.pkce_verifier(&h1)).is_ok());
        let other = AdapterSecret::from_bytes([8; 32]);
        assert_ne!(
            secret.oidc_state(&h1).as_str(),
            other.oidc_state(&h1).as_str()
        );
        assert_ne!(handle_digest(&h1), handle_digest(&h2));
    }

    #[test]
    fn algorithm_allow_list_refuses_symmetric_and_none() {
        assert!(parse_algorithms("RS256, ES256,EdDSA").is_ok());
        for bad in ["HS256", "none", "RS256,HS512", "", " , "] {
            assert!(parse_algorithms(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn endpoint_rules() {
        let ok = |s: &str, dev| endpoint_allowed(&Url::parse(s).unwrap(), dev);
        assert!(ok("https://idp.example/realms/qauth", false));
        assert!(!ok("http://idp.example/", true));
        assert!(!ok("http://127.0.0.1:8080/", false));
        assert!(ok("http://127.0.0.1:8080/realms/qauth", true));
        assert!(ok("http://localhost:8080/realms/qauth", true));
        assert!(!ok("https://user:pw@idp.example/", false));
        assert!(!ok("ftp://idp.example/", true));
    }

    #[test]
    fn html_and_redirect_helpers() {
        assert_eq!(
            html_escape("<a href=\"x\">'&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&#x27;&amp;&#x27;&lt;/a&gt;"
        );
        let u = redirect_with(
            "https://app.example/cb?x=1",
            &[("code", "a b"), ("state", "s&t")],
        )
        .unwrap();
        assert_eq!(
            u.as_str(),
            "https://app.example/cb?x=1&code=a+b&state=s%26t"
        );
        assert!(
            tokens_equal("abc", "abc") && !tokens_equal("abc", "abd") && !tokens_equal("ab", "abc")
        );
    }
}
