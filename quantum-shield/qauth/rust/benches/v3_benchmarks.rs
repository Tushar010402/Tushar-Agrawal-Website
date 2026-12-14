//! QAuth v3 micro-benchmarks: the operations that dominate request cost.
//! Run: cargo bench --features postgres-state --bench v3_benchmarks
//! Results are hardware-specific measurements, not targets or guarantees;
//! compare against OAuth/OIDC + DPoP/mTLS on the same machine before drawing
//! conclusions.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use criterion::{black_box, criterion_group, criterion_main, Criterion};
use qauth::authorization::{create_enrollment_proof, verify_enrollment_proof};
use qauth::crypto::{EncryptionKey, IssuerSigningKeys, IssuerVerifyingKeys};
use qauth::policy::{EvaluationContext, Policy, PolicyEngine};
use qauth::token::{ProofBinding, QToken, QTokenPayload, QTokenValidator, TokenType};

const ISSUER: &str = "https://issuer.example.test/";
const AUDIENCE: &str = "https://resource.example.test";

fn public(k: &IssuerSigningKeys) -> IssuerVerifyingKeys {
    IssuerVerifyingKeys::from_bytes(&k.ed25519.public_key_bytes(), &k.mldsa.public_key_bytes())
        .unwrap()
}

fn payload() -> QTokenPayload {
    let mut p = QTokenPayload::new(
        b"oidc:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_vec(),
        ISSUER.into(),
        vec![AUDIENCE.into()],
        "urn:qauth:bench:read".into(),
        600,
    );
    p.cst.insert("tenant".into(), serde_json::json!("bench"));
    p.cst.insert(
        "grant".into(),
        serde_json::json!("0123456789abcdef0123456789abcdef"),
    );
    p.cst
        .insert("application_id".into(), serde_json::json!("bench-app"));
    p
}

fn v3(c: &mut Criterion) {
    let keys = IssuerSigningKeys::generate();
    let enc = EncryptionKey::generate();
    let binding = ProofBinding::new([0; 32], [7; 32], None);
    let token = QToken::create(TokenType::Access, &payload(), binding.clone(), &keys, &enc)
        .unwrap()
        .encode();
    let validator = QTokenValidator::new(
        public(&keys),
        EncryptionKey::from_bytes(enc.to_bytes()),
        ISSUER.into(),
        AUDIENCE.into(),
    );
    let client = IssuerSigningKeys::generate();
    let client_public = public(&client);
    let proof = create_enrollment_proof(&client, "bench", ISSUER, "bench-app").unwrap();
    let policy_json = r#"{"id":"urn:qauth:bench:read","version":"v1","issuer":"https://issuer.example.test/",
        "rules":[{"effect":"deny","resources":["admin/*"],"actions":["*"]},
                 {"effect":"allow","resources":["demo/*"],"actions":["read"]}]}"#;
    let mut engine = PolicyEngine::new();
    engine
        .load_policy(Policy::parse_validated(policy_json, "urn:qauth:bench:read", ISSUER).unwrap());
    let mut ctx = EvaluationContext::default();
    ctx.resource.path = "demo/resource".into();
    ctx.request.action = "read".into();

    // Sizes (printed once): what proxies, headers and links must carry.
    println!(
        "v3 sizes: access token {} chars (base64url), request proof {} chars, \
         hybrid public keys {} chars (Ed25519 + ML-DSA-65, base64url)",
        token.len(),
        proof.len(),
        URL_SAFE_NO_PAD
            .encode(keys.ed25519.public_key_bytes())
            .len()
            + URL_SAFE_NO_PAD.encode(keys.mldsa.public_key_bytes()).len()
    );

    let mut g = c.benchmark_group("v3");
    g.sample_size(30);
    g.bench_function("hybrid_keygen", |b| b.iter(IssuerSigningKeys::generate));
    g.bench_function("token_issue", |b| {
        b.iter(|| {
            QToken::create(TokenType::Access, &payload(), binding.clone(), &keys, &enc).unwrap()
        })
    });
    g.bench_function("token_validate", |b| {
        b.iter(|| validator.validate_string(black_box(&token)).unwrap())
    });
    g.bench_function("proof_create", |b| {
        b.iter(|| create_enrollment_proof(&client, "bench", ISSUER, "bench-app").unwrap())
    });
    g.bench_function("proof_verify", |b| {
        b.iter(|| {
            verify_enrollment_proof(
                &client_public,
                "bench",
                ISSUER,
                "bench-app",
                black_box(&proof),
            )
            .unwrap()
        })
    });
    g.bench_function("policy_evaluate", |b| {
        b.iter(|| {
            engine
                .evaluate("urn:qauth:bench:read", black_box(&ctx))
                .unwrap()
        })
    });
    g.finish();
}

criterion_group!(benches, v3);
criterion_main!(benches);
