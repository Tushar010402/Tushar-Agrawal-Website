//! Research comparison profiles (benchmark harness only, never product code).
//!
//! Each profile builds the authentication material a client attaches to one
//! synthetic payment request and performs the per-request verification work a
//! resource server must do, including a single-use replay check against an
//! in-memory set (identical for every proof-of-possession profile; database
//! cost is measured separately end to end). Reference constructions follow
//! RFC 7515/7519 (JWS/JWT), RFC 7638 (JWK thumbprint), RFC 9449 (DPoP),
//! RFC 8705 (certificate-bound tokens), RFC 9421 (HTTP Message Signatures) and
//! RFC 9530 (Content-Digest). The ML-DSA JOSE "AKP" key type and "ML-DSA-65"
//! alg name follow the IETF ML-DSA-for-JOSE/COSE specification; the hybrid
//! reference ("ML-DSA-65+Ed25519") is an experimental, clearly labelled
//! construction: two independent signatures over the same JWS signing input,
//! not the IETF composite-signature encoding.
#![allow(dead_code)]

use base64::{engine::general_purpose::STANDARD, engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signer as _, Verifier as _};
use pqcrypto_mldsa::mldsa65;
use pqcrypto_traits::sign::{DetachedSignature as _, PublicKey as _};
use qauth::crypto::{EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys};
use qauth::policy::{EvaluationContext, PolicyEngine};
use qauth::request::{
    encode_reference, token_reference, ClientKeyCache, HybridRequestProof, RequestInput,
    RequestSecurityState, RequestValidator, SecurityCheck, TokenPresentation,
    TokenVerificationCache, TrustedBindings,
};
use qauth::token::{QTokenBuilder, QTokenValidator};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::Mutex;

pub const ISSUER: &str = "https://issuer.example.test/";
pub const AUDIENCE: &str = "https://pay.example.test";
pub const TARGET: &str = "https://pay.example.test/v3/demo/payments";
pub const METHOD: &str = "POST";
pub const BODY: &[u8] =
    br#"{"amount_minor":125000,"currency":"EUR","recipient":"acct-7f3a","reference":"inv-2026-0042"}"#;
const SUBJECT: &str = "oidc:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const GRANT: &str = "0123456789abcdef0123456789abcdef";
const POLICY: &str = "urn:qauth:bench:pay";

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Single-use replay set shared by every proof-of-possession profile.
#[derive(Default)]
pub struct Replay(Mutex<HashSet<Vec<u8>>>);

impl Replay {
    fn consume(&self, key: &[u8]) -> bool {
        self.0.lock().unwrap().insert(key.to_vec())
    }
}

impl RequestSecurityState for Replay {
    fn check_and_consume(&self, check: &SecurityCheck<'_>) -> qauth::error::Result<bool> {
        let mut key = check.client_id.to_vec();
        key.extend_from_slice(&check.nonce);
        Ok(self.consume(&key))
    }
}

// ---------------------------------------------------------------- signers

/// Signature algorithms of the reference profiles.
// Benchmark-only value type built once per profile; boxing would add an
// indirection to the measured signing path for no benefit.
#[allow(clippy::large_enum_variant)]
pub enum Key {
    EdDsa(ed25519_dalek::SigningKey),
    Es256(p256::ecdsa::SigningKey),
    MlDsa65(mldsa65::PublicKey, mldsa65::SecretKey),
    /// Experimental hybrid reference: Ed25519 signature ‖ ML-DSA-65 signature.
    Hybrid(
        ed25519_dalek::SigningKey,
        mldsa65::PublicKey,
        mldsa65::SecretKey,
    ),
}

impl Key {
    pub fn generate(alg: &str) -> Self {
        match alg {
            "EdDSA" => Key::EdDsa(ed25519_dalek::SigningKey::from_bytes(&rand::random())),
            "ES256" => loop {
                let bytes: [u8; 32] = rand::random();
                if let Ok(k) = p256::ecdsa::SigningKey::from_slice(&bytes) {
                    break Key::Es256(k);
                }
            },
            "ML-DSA-65" => {
                let (p, s) = mldsa65::keypair();
                Key::MlDsa65(p, s)
            },
            "ML-DSA-65+Ed25519" => {
                let (p, s) = mldsa65::keypair();
                Key::Hybrid(ed25519_dalek::SigningKey::from_bytes(&rand::random()), p, s)
            },
            _ => unreachable!(),
        }
    }

    pub fn alg(&self) -> &'static str {
        match self {
            Key::EdDsa(_) => "EdDSA",
            Key::Es256(_) => "ES256",
            Key::MlDsa65(..) => "ML-DSA-65",
            Key::Hybrid(..) => "ML-DSA-65+Ed25519",
        }
    }

    pub fn sign(&self, msg: &[u8]) -> Vec<u8> {
        match self {
            Key::EdDsa(k) => k.sign(msg).to_bytes().to_vec(),
            Key::Es256(k) => {
                let s: p256::ecdsa::Signature = p256::ecdsa::signature::Signer::sign(k, msg);
                s.to_bytes().to_vec()
            },
            Key::MlDsa65(_, s) => mldsa65::detached_sign(msg, s).as_bytes().to_vec(),
            Key::Hybrid(e, _, s) => {
                let mut out = e.sign(msg).to_bytes().to_vec();
                out.extend_from_slice(mldsa65::detached_sign(msg, s).as_bytes());
                out
            },
        }
    }

    pub fn public(&self) -> Public {
        match self {
            Key::EdDsa(k) => Public::EdDsa(k.verifying_key()),
            Key::Es256(k) => Public::Es256(*k.verifying_key()),
            Key::MlDsa65(p, _) => Public::MlDsa65(*p),
            Key::Hybrid(e, p, _) => Public::Hybrid(e.verifying_key(), *p),
        }
    }
}

#[derive(Clone)]
pub enum Public {
    EdDsa(ed25519_dalek::VerifyingKey),
    Es256(p256::ecdsa::VerifyingKey),
    MlDsa65(mldsa65::PublicKey),
    Hybrid(ed25519_dalek::VerifyingKey, mldsa65::PublicKey),
}

impl Public {
    pub fn verify(&self, msg: &[u8], sig: &[u8]) -> bool {
        match self {
            Public::EdDsa(k) => ed25519_dalek::Signature::from_slice(sig)
                .map(|s| k.verify(msg, &s).is_ok())
                .unwrap_or(false),
            Public::Es256(k) => p256::ecdsa::Signature::from_slice(sig)
                .map(|s| p256::ecdsa::signature::Verifier::verify(k, msg, &s).is_ok())
                .unwrap_or(false),
            Public::MlDsa65(p) => mldsa65::DetachedSignature::from_bytes(sig)
                .map(|s| mldsa65::verify_detached_signature(&s, msg, p).is_ok())
                .unwrap_or(false),
            // AND-composition: both components must verify.
            Public::Hybrid(e, p) => {
                sig.len() > 64
                    && Public::EdDsa(*e).verify(msg, &sig[..64])
                    && Public::MlDsa65(*p).verify(msg, &sig[64..])
            },
        }
    }

    /// JWK (RFC 7517/8037/7518; "AKP" for ML-DSA per the IETF JOSE spec).
    pub fn jwk(&self) -> Value {
        match self {
            Public::EdDsa(k) => json!({"crv":"Ed25519","kty":"OKP","x":b64(k.as_bytes())}),
            Public::Es256(k) => {
                let p = k.to_sec1_point(false);
                json!({"crv":"P-256","kty":"EC","x":b64(p.x().unwrap()),"y":b64(p.y().unwrap())})
            },
            Public::MlDsa65(p) => json!({"alg":"ML-DSA-65","kty":"AKP","pub":b64(p.as_bytes())}),
            Public::Hybrid(e, p) => json!({"alg":"ML-DSA-65+Ed25519","kty":"AKP",
                "pub":b64(&[e.as_bytes().as_slice(), p.as_bytes()].concat())}),
        }
    }

    /// RFC 7638 thumbprint over the required members in lexicographic order
    /// (serde_json's default map is ordered, giving the canonical form).
    pub fn thumbprint(jwk: &Value) -> Option<String> {
        let required: &[&str] = match jwk.get("kty")?.as_str()? {
            "OKP" => &["crv", "kty", "x"],
            "EC" => &["crv", "kty", "x", "y"],
            "AKP" => &["alg", "kty", "pub"],
            _ => return None,
        };
        let mut m = serde_json::Map::new();
        for k in required {
            m.insert((*k).into(), jwk.get(*k)?.clone());
        }
        Some(b64(&sha256(
            serde_json::to_string(&Value::Object(m)).ok()?.as_bytes(),
        )))
    }

    pub fn from_jwk(jwk: &Value) -> Option<Self> {
        let d = |k: &str| URL_SAFE_NO_PAD.decode(jwk.get(k)?.as_str()?).ok();
        match (
            jwk.get("kty")?.as_str()?,
            jwk.get("crv").and_then(Value::as_str),
        ) {
            ("OKP", Some("Ed25519")) => Some(Public::EdDsa(
                ed25519_dalek::VerifyingKey::from_bytes(&d("x")?.try_into().ok()?).ok()?,
            )),
            ("EC", Some("P-256")) => {
                let mut sec1 = vec![4u8];
                sec1.extend(d("x")?);
                sec1.extend(d("y")?);
                Some(Public::Es256(
                    p256::ecdsa::VerifyingKey::from_sec1_bytes(&sec1).ok()?,
                ))
            },
            ("AKP", _) => {
                let raw = d("pub")?;
                match jwk.get("alg")?.as_str()? {
                    "ML-DSA-65" => {
                        Some(Public::MlDsa65(mldsa65::PublicKey::from_bytes(&raw).ok()?))
                    },
                    "ML-DSA-65+Ed25519" if raw.len() > 32 => Some(Public::Hybrid(
                        ed25519_dalek::VerifyingKey::from_bytes(&raw[..32].try_into().ok()?)
                            .ok()?,
                        mldsa65::PublicKey::from_bytes(&raw[32..]).ok()?,
                    )),
                    _ => None,
                }
            },
            _ => None,
        }
    }
}

// ---------------------------------------------------------------- JWS

pub fn jws(key: &Key, header: Value, payload: &Value) -> String {
    let input = format!(
        "{}.{}",
        b64(serde_json::to_string(&header).unwrap().as_bytes()),
        b64(serde_json::to_string(payload).unwrap().as_bytes())
    );
    let sig = key.sign(input.as_bytes());
    format!("{input}.{}", b64(&sig))
}

/// Parse and verify a compact JWS; the key may depend on the header.
pub fn jws_verify(
    token: &str,
    key_for: impl FnOnce(&Value) -> Option<Public>,
) -> Option<(Value, Value)> {
    let mut parts = token.split('.');
    let (h, p, s) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(h).ok()?).ok()?;
    let key = key_for(&header)?;
    let sig = URL_SAFE_NO_PAD.decode(s).ok()?;
    if !key.verify(&token.as_bytes()[..h.len() + 1 + p.len()], &sig) {
        return None;
    }
    let payload: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p).ok()?).ok()?;
    Some((header, payload))
}

fn access_claims(cnf: Option<Value>) -> Value {
    let mut v = json!({"iss":ISSUER,"sub":SUBJECT,"aud":AUDIENCE,"iat":now(),"nbf":now(),
        "exp":now()+600,"jti":b64(&rand::random::<[u8;16]>()),"scope":"payments:pay",
        "client_id":"bench-app","grant":GRANT});
    if let Some(c) = cnf {
        v["cnf"] = c;
    }
    v
}

fn check_access(header: &Value, claims: &Value, alg: &str) -> bool {
    let t = now();
    header["alg"] == alg
        && claims["iss"] == ISSUER
        && claims["aud"] == AUDIENCE
        && claims["exp"].as_i64().is_some_and(|e| e > t)
        && claims["nbf"].as_i64().is_some_and(|n| n <= t + 60)
}

// ---------------------------------------------------------------- profiles

/// Authentication material attached to one request (header name, value).
pub type Headers = Vec<(&'static str, String)>;

pub fn auth_bytes(headers: &Headers) -> usize {
    // HTTP/1.1 field-line size: name ": " value CRLF.
    headers.iter().map(|(n, v)| n.len() + 2 + v.len() + 2).sum()
}

pub trait Profile: Sync {
    fn name(&self) -> &'static str;
    /// Properties, for the comparison matrix.
    fn properties(&self) -> &'static str;
    /// Client side: material for one request with this body.
    fn client(&self, body: &[u8]) -> Headers;
    /// Server side: full per-request verification incl. replay; true = accept.
    fn server(&self, headers: &Headers, body: &[u8]) -> bool;
}

fn get<'a>(h: &'a Headers, name: &str) -> Option<&'a str> {
    h.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
}

/// Profile 1, OAuth 2.0 bearer JWT (RFC 6750 / 9068 style). No possession proof, no
/// request or body binding, no replay protection.
pub struct Bearer {
    pub issuer: Key,
    pub token: String,
}

impl Bearer {
    pub fn new(alg: &str) -> Self {
        let issuer = Key::generate(alg);
        let token = jws(
            &issuer,
            json!({"alg":issuer.alg(),"typ":"at+jwt"}),
            &access_claims(None),
        );
        Self { issuer, token }
    }
}

impl Profile for Bearer {
    fn name(&self) -> &'static str {
        match self.issuer.alg() {
            "EdDSA" => "bearer-jwt-eddsa",
            "ES256" => "bearer-jwt-es256",
            "ML-DSA-65" => "bearer-jwt-mldsa65",
            _ => "bearer-jwt-hybrid",
        }
    }
    fn properties(&self) -> &'static str {
        "no PoP; stolen token usable; no body binding; no replay protection"
    }
    fn client(&self, _body: &[u8]) -> Headers {
        vec![("authorization", format!("Bearer {}", self.token))]
    }
    fn server(&self, h: &Headers, _body: &[u8]) -> bool {
        let Some(t) = get(h, "authorization").and_then(|v| v.strip_prefix("Bearer ")) else {
            return false;
        };
        let alg = self.issuer.alg();
        jws_verify(t, |_| Some(self.issuer.public()))
            .is_some_and(|(hd, c)| check_access(&hd, &c, alg))
    }
}

/// Profile 2, DPoP (RFC 9449): access token bound to the JWK thumbprint; a fresh
/// DPoP proof JWT (carrying the public JWK) per request over htm, htu, iat,
/// jti and ath. The body is not covered by RFC 9449.
pub struct Dpop {
    pub issuer: Key,
    pub client: Key,
    pub token: String,
    pub replay: Replay,
    label: &'static str,
}

impl Dpop {
    pub fn new(issuer_alg: &str, client_alg: &str, label: &'static str) -> Self {
        let issuer = Key::generate(issuer_alg);
        let client = Key::generate(client_alg);
        let jkt = Public::thumbprint(&client.public().jwk()).unwrap();
        let token = jws(
            &issuer,
            json!({"alg":issuer.alg(),"typ":"at+jwt"}),
            &access_claims(Some(json!({ "jkt": jkt }))),
        );
        Self {
            issuer,
            client,
            token,
            replay: Replay::default(),
            label,
        }
    }
}

impl Profile for Dpop {
    fn name(&self) -> &'static str {
        self.label
    }
    fn properties(&self) -> &'static str {
        "PoP per request (method+URI+token hash); body NOT covered; jti replay set; JWK in every proof"
    }
    fn client(&self, _body: &[u8]) -> Headers {
        let proof = jws(
            &self.client,
            json!({"typ":"dpop+jwt","alg":self.client.alg(),"jwk":self.client.public().jwk()}),
            &json!({"jti":b64(&rand::random::<[u8;16]>()),"htm":METHOD,"htu":TARGET,
                "iat":now(),"ath":b64(&sha256(self.token.as_bytes()))}),
        );
        vec![
            ("authorization", format!("DPoP {}", self.token)),
            ("dpop", proof),
        ]
    }
    fn server(&self, h: &Headers, _body: &[u8]) -> bool {
        let (Some(at), Some(proof)) = (
            get(h, "authorization").and_then(|v| v.strip_prefix("DPoP ")),
            get(h, "dpop"),
        ) else {
            return false;
        };
        let alg = self.issuer.alg();
        let Some((ah, claims)) = jws_verify(at, |_| Some(self.issuer.public())) else {
            return false;
        };
        if !check_access(&ah, &claims, alg) {
            return false;
        }
        let mut jkt = None;
        let calg = self.client.alg();
        let Some((ph, pc)) = jws_verify(proof, |hd| {
            if hd["typ"] != "dpop+jwt" || hd["alg"] != calg {
                return None;
            }
            jkt = Public::thumbprint(&hd["jwk"]);
            Public::from_jwk(&hd["jwk"])
        }) else {
            return false;
        };
        let _ = ph;
        let t = now();
        jkt.as_deref() == claims["cnf"]["jkt"].as_str()
            && pc["htm"] == METHOD
            && pc["htu"] == TARGET
            && pc["iat"].as_i64().is_some_and(|i| (i - t).abs() <= 60)
            && pc["ath"].as_str() == Some(&b64(&sha256(at.as_bytes())))
            && pc["jti"]
                .as_str()
                .is_some_and(|j| self.replay.consume(j.as_bytes()))
    }
}

/// Profile 3, OAuth mutual TLS (RFC 8705): certificate-bound token. Per request the
/// server compares the token's x5t#S256 to the client certificate the TLS
/// layer already authenticated (TLS handshake cost is NOT measured here). No
/// per-request signature, body binding or replay protection above TLS.
pub struct Mtls {
    pub issuer: Key,
    pub token: String,
    pub cert_der: Vec<u8>,
}

impl Mtls {
    pub fn new(alg: &str, cert_der_len: usize) -> Self {
        let issuer = Key::generate(alg);
        let cert_der: Vec<u8> = (0..cert_der_len).map(|_| rand::random::<u8>()).collect();
        let token = jws(
            &issuer,
            json!({"alg":issuer.alg(),"typ":"at+jwt"}),
            &access_claims(Some(json!({"x5t#S256": b64(&sha256(&cert_der))}))),
        );
        Self {
            issuer,
            token,
            cert_der,
        }
    }
}

impl Profile for Mtls {
    fn name(&self) -> &'static str {
        match self.issuer.alg() {
            "EdDSA" => "mtls-bound-jwt-eddsa",
            _ => "mtls-bound-jwt-mldsa65",
        }
    }
    fn properties(&self) -> &'static str {
        "channel-bound (TLS client cert); no per-request signature; body integrity only in-channel; TLS terminators break binding"
    }
    fn client(&self, _body: &[u8]) -> Headers {
        vec![("authorization", format!("Bearer {}", self.token))]
    }
    fn server(&self, h: &Headers, _body: &[u8]) -> bool {
        let Some(t) = get(h, "authorization").and_then(|v| v.strip_prefix("Bearer ")) else {
            return false;
        };
        let alg = self.issuer.alg();
        // Thumbprint of the peer certificate presented to the TLS layer.
        let peer = b64(&sha256(&self.cert_der));
        jws_verify(t, |_| Some(self.issuer.public())).is_some_and(|(hd, c)| {
            check_access(&hd, &c, alg) && c["cnf"]["x5t#S256"].as_str() == Some(&peer)
        })
    }
}

/// Profile 4, HTTP Message Signatures (RFC 9421) + Content-Digest (RFC 9530) with a
/// key-bound access token: signature over @method, @target-uri,
/// content-digest and authorization, with created and nonce parameters; the
/// client key is registered (keyid), not sent per request.
pub struct HttpSig {
    pub issuer: Key,
    pub client: Key,
    pub client_public: Public,
    pub token: String,
    pub replay: Replay,
    label: &'static str,
    /// Experimental hybrid: two RFC 9421 signatures (sig1 Ed25519, sig2 ML-DSA-65).
    pub second: Option<Key>,
    /// Control: cache verified access-token claims by token digest (the same
    /// optimisation QAuth compact applies), re-checking time every request.
    pub token_cache: Option<Mutex<std::collections::HashMap<[u8; 32], Value>>>,
}

impl HttpSig {
    pub fn new(issuer_alg: &str, client_alg: &str, label: &'static str) -> Self {
        let issuer = Key::generate(issuer_alg);
        let (client, second) = match client_alg {
            "hybrid" => (Key::generate("EdDSA"), Some(Key::generate("ML-DSA-65"))),
            a => (Key::generate(a), None),
        };
        let client_public = client.public();
        let token = jws(
            &issuer,
            json!({"alg":issuer.alg(),"typ":"at+jwt"}),
            &access_claims(Some(json!({"kid":"client-key-1"}))),
        );
        Self {
            issuer,
            client,
            client_public,
            token,
            replay: Replay::default(),
            label,
            second,
            token_cache: None,
        }
    }

    pub fn with_token_cache(mut self, label: &'static str) -> Self {
        self.token_cache = Some(Mutex::new(std::collections::HashMap::new()));
        self.label = label;
        self
    }

    fn base(&self, digest: &str, auth: &str, params: &str) -> String {
        format!(
            "\"@method\": {METHOD}\n\"@target-uri\": {TARGET}\n\"content-digest\": {digest}\n\
             \"authorization\": {auth}\n\"@signature-params\": {params}"
        )
    }
}

fn content_digest(body: &[u8]) -> String {
    format!("sha-256=:{}:", STANDARD.encode(sha256(body)))
}

impl Profile for HttpSig {
    fn name(&self) -> &'static str {
        self.label
    }
    fn properties(&self) -> &'static str {
        "PoP per request over method, URI, body digest and token; nonce replay set; registered keyid"
    }
    fn client(&self, body: &[u8]) -> Headers {
        let digest = content_digest(body);
        let auth = format!("Bearer {}", self.token);
        let nonce = b64(&rand::random::<[u8; 16]>());
        let mut inputs = Vec::new();
        let mut sigs = Vec::new();
        let keys: Vec<(&str, &Key)> = std::iter::once(("sig1", &self.client))
            .chain(self.second.as_ref().map(|k| ("sig2", k)))
            .collect();
        for (label, key) in keys {
            let alg = match key.alg() {
                "EdDSA" => "ed25519",
                "ES256" => "ecdsa-p256-sha256",
                _ => "ml-dsa-65",
            };
            let params = format!(
                "(\"@method\" \"@target-uri\" \"content-digest\" \"authorization\");created={};nonce=\"{nonce}\";keyid=\"client-key-1\";alg=\"{alg}\"",
                now()
            );
            let sig = key.sign(self.base(&digest, &auth, &params).as_bytes());
            inputs.push(format!("{label}={params}"));
            sigs.push(format!("{label}=:{}:", STANDARD.encode(sig)));
        }
        vec![
            ("authorization", auth),
            ("content-digest", digest),
            ("signature-input", inputs.join(", ")),
            ("signature", sigs.join(", ")),
        ]
    }
    fn server(&self, h: &Headers, body: &[u8]) -> bool {
        let (Some(auth), Some(digest), Some(inputs), Some(sigs)) = (
            get(h, "authorization"),
            get(h, "content-digest"),
            get(h, "signature-input"),
            get(h, "signature"),
        ) else {
            return false;
        };
        if digest != content_digest(body) {
            return false;
        }
        let Some(at) = auth.strip_prefix("Bearer ") else {
            return false;
        };
        let alg = self.issuer.alg();
        let token_digest = sha256(at.as_bytes());
        let cached = self
            .token_cache
            .as_ref()
            .and_then(|c| c.lock().unwrap().get(&token_digest).cloned());
        let claims = match cached {
            Some(claims) => claims,
            None => {
                let Some((ah, claims)) = jws_verify(at, |_| Some(self.issuer.public())) else {
                    return false;
                };
                if ah["alg"] != alg {
                    return false;
                }
                if let Some(c) = &self.token_cache {
                    c.lock().unwrap().insert(token_digest, claims.clone());
                }
                claims
            },
        };
        let t = now();
        if claims["iss"] != ISSUER
            || claims["aud"] != AUDIENCE
            || claims["exp"].as_i64().is_none_or(|e| e <= t)
            || claims["nbf"].as_i64().is_none_or(|n| n > t + 60)
            || claims["cnf"]["kid"] != "client-key-1"
        {
            return false;
        }
        let publics: Vec<Public> = std::iter::once(self.client_public.clone())
            .chain(self.second.as_ref().map(Key::public))
            .collect();
        let inputs: Vec<&str> = inputs.split(", ").collect();
        let sigs: Vec<&str> = sigs.split(", ").collect();
        if inputs.len() != publics.len() || sigs.len() != publics.len() {
            return false;
        }
        let mut nonce = None;
        for ((input, sig), public) in inputs.iter().zip(&sigs).zip(&publics) {
            let Some((_, params)) = input.split_once('=') else {
                return false;
            };
            let Some(raw) = sig
                .split_once("=:")
                .and_then(|(_, s)| s.strip_suffix(':'))
                .and_then(|s| STANDARD.decode(s).ok())
            else {
                return false;
            };
            let created = params
                .split(";created=")
                .nth(1)
                .and_then(|v| v.split(';').next())
                .and_then(|v| v.parse::<i64>().ok());
            let n = params
                .split(";nonce=\"")
                .nth(1)
                .and_then(|v| v.split('"').next());
            if created.is_none_or(|c| (c - now()).abs() > 60)
                || n.is_none()
                || (nonce.is_some() && nonce != n)
                || !public.verify(self.base(digest, auth, params).as_bytes(), &raw)
            {
                return false;
            }
            nonce = n;
        }
        nonce.is_some_and(|n| self.replay.consume(n.as_bytes()))
    }
}

/// 6/7. QAuth v3 through the real library gate (token validation incl.
/// decryption, binding, hybrid request proof over method/target/body/token,
/// live policy evaluation, replay). Full: token + proof + client public keys
/// (as qauth-http requires today). Compact: token reference + proof + client
/// key ID, served from the verification caches.
pub struct QAuth {
    pub client: IssuerSigningKeys,
    pub client_public: IssuerVerifyingKeys,
    pub token: String,
    pub validator: QTokenValidator,
    pub policies: PolicyEngine,
    pub replay: Replay,
    pub cache: TokenVerificationCache,
    pub clients: ClientKeyCache,
    pub compact: bool,
}

impl QAuth {
    pub fn new(compact: bool) -> Self {
        let issuer = IssuerSigningKeys::generate();
        let client = IssuerSigningKeys::generate();
        let client_public = IssuerVerifyingKeys::from_bytes(
            &client.ed25519.public_key_bytes(),
            &client.mldsa.public_key_bytes(),
        )
        .unwrap();
        let enc = EncryptionKey::generate();
        let token = QTokenBuilder::access_token()
            .subject(SUBJECT.as_bytes().to_vec())
            .issuer(ISSUER)
            .audience(AUDIENCE)
            .policy_ref(POLICY)
            .validity_seconds(600)
            .claim("tenant", json!("bench"))
            .claim("grant", json!(GRANT))
            .claim("application_id", json!("bench-app"))
            .hybrid_client(&client_public)
            .build(&issuer, &enc)
            .unwrap()
            .encode();
        let validator = QTokenValidator::new(
            IssuerVerifyingKeys::from_bytes(
                &issuer.ed25519.public_key_bytes(),
                &issuer.mldsa.public_key_bytes(),
            )
            .unwrap(),
            EncryptionKey::from_bytes(enc.to_bytes()),
            ISSUER.into(),
            AUDIENCE.into(),
        );
        let mut policies = PolicyEngine::new();
        policies
            .load_policy_json(&format!(
                r#"{{"id":"{POLICY}","version":"1","issuer":"{ISSUER}",
                "rules":[{{"effect":"allow","resources":["demo/payments"],"actions":["pay"]}}]}}"#
            ))
            .unwrap();
        let q = Self {
            client,
            client_public,
            token,
            validator,
            policies,
            replay: Replay::default(),
            cache: TokenVerificationCache::new(1024),
            clients: ClientKeyCache::new(1024),
            compact,
        };
        if compact {
            // Warm the cache with one full presentation, as a real client's
            // first request on a connection to this instance would.
            let headers = q.headers(BODY, false);
            assert!(q.verify(&headers, BODY, false));
        }
        q
    }

    fn verify(&self, h: &Headers, body: &[u8], compact: bool) -> bool {
        let gate = RequestValidator::new(&self.validator, &self.policies, &self.replay, "bench")
            .unwrap()
            .with_cache(&self.cache);
        let mut context = EvaluationContext::default();
        context.resource.path = "demo/payments".into();
        context.request.action = "pay".into();
        let input = RequestInput {
            method: METHOD,
            target: TARGET,
            body: Some(body),
        };
        let Some(proof) = get(h, "x-qauth-proof") else {
            return false;
        };
        if compact {
            // Client key ID -> cached key set (here the single enrolled key).
            let Some(id) = get(h, "x-qauth-client-key-id")
                .and_then(|v| qauth::request::decode_reference(v).ok())
            else {
                return false;
            };
            let Some(client) = self.clients.get(&id) else {
                return false;
            };
            let Some(reference) = get(h, "authorization")
                .and_then(|v| v.strip_prefix("QAuth-Ref "))
                .and_then(|v| qauth::request::decode_reference(v).ok())
            else {
                return false;
            };
            gate.authorize_presented(
                TokenPresentation::Reference(&reference),
                proof,
                &client,
                &input,
                TrustedBindings::default(),
                context,
            )
            .is_ok()
        } else {
            let (Some(token), Some(ed), Some(ml)) = (
                get(h, "authorization").and_then(|v| v.strip_prefix("QAuth ")),
                get(h, "x-qauth-ed25519"),
                get(h, "x-qauth-mldsa65"),
            ) else {
                return false;
            };
            let Ok(client) = qauth::keyfile::parse_public_keys(ed, ml) else {
                return false;
            };
            let ok = gate
                .authorize(
                    token,
                    proof,
                    &client,
                    &input,
                    TrustedBindings::default(),
                    context,
                )
                .is_ok();
            if ok {
                self.clients.insert(&client);
            }
            ok
        }
    }
}

impl Profile for QAuth {
    fn name(&self) -> &'static str {
        if self.compact {
            "qauth-v3-compact"
        } else {
            "qauth-v3-full"
        }
    }
    fn properties(&self) -> &'static str {
        "hybrid Ed25519+ML-DSA-65 token and per-request PoP over method, target, body and token; encrypted claims; live policy; nonce replay"
    }
    fn client(&self, body: &[u8]) -> Headers {
        self.headers(body, self.compact)
    }
    fn server(&self, h: &Headers, body: &[u8]) -> bool {
        self.verify(h, body, self.compact)
    }
}

impl QAuth {
    pub fn headers(&self, body: &[u8], compact: bool) -> Headers {
        let input = RequestInput {
            method: METHOD,
            target: TARGET,
            body: Some(body),
        };
        let proof = HybridRequestProof::create(&self.client, &self.token, &input)
            .unwrap()
            .encode();
        if compact {
            vec![
                (
                    "authorization",
                    format!(
                        "QAuth-Ref {}",
                        encode_reference(&token_reference(&self.token))
                    ),
                ),
                ("x-qauth-proof", proof),
                (
                    "x-qauth-client-key-id",
                    encode_reference(&self.client_public.key_id()),
                ),
            ]
        } else {
            vec![
                ("authorization", format!("QAuth {}", self.token)),
                ("x-qauth-proof", proof),
                (
                    "x-qauth-ed25519",
                    b64(&self.client.ed25519.public_key_bytes()),
                ),
                (
                    "x-qauth-mldsa65",
                    b64(&self.client.mldsa.public_key_bytes()),
                ),
            ]
        }
    }
}

/// Every profile, in matrix order.
pub fn all() -> Vec<Box<dyn Profile>> {
    vec![
        Box::new(Bearer::new("EdDSA")),
        Box::new(Bearer::new("ES256")),
        Box::new(Dpop::new("EdDSA", "EdDSA", "dpop-eddsa")),
        Box::new(Dpop::new("ES256", "ES256", "dpop-es256")),
        Box::new(Mtls::new("EdDSA", 600)),
        Box::new(HttpSig::new("EdDSA", "EdDSA", "httpsig-digest-eddsa")),
        Box::new(Bearer::new("ML-DSA-65")),
        Box::new(Dpop::new("ML-DSA-65", "ML-DSA-65", "pq-dpop-mldsa65")),
        Box::new(Dpop::new(
            "ML-DSA-65+Ed25519",
            "ML-DSA-65+Ed25519",
            "hybrid-dpop-reference",
        )),
        Box::new(HttpSig::new(
            "ML-DSA-65",
            "ML-DSA-65",
            "pq-httpsig-digest-mldsa65",
        )),
        Box::new(HttpSig::new(
            "ML-DSA-65+Ed25519",
            "hybrid",
            "hybrid-httpsig-digest-reference",
        )),
        Box::new(
            HttpSig::new("ML-DSA-65+Ed25519", "hybrid", "")
                .with_token_cache("hybrid-httpsig-digest-reference-cached"),
        ),
        Box::new(QAuth::new(false)),
        Box::new(QAuth::new(true)),
    ]
}
