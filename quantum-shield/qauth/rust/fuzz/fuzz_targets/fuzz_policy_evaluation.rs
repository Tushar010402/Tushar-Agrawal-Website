//! Fuzz policy publication validation and evaluation of accepted policies.
#![no_main]

use libfuzzer_sys::fuzz_target;
use qauth::policy::{EvaluationContext, Policy, PolicyEngine};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Ok(policy) = Policy::parse_validated(text, "urn:fuzz", "https://issuer.example.test/") {
        let mut engine = PolicyEngine::new();
        engine.load_policy(policy);
        let mut ctx = EvaluationContext::default();
        ctx.resource.path = "demo/resource".into();
        ctx.request.action = "read".into();
        let _ = engine.evaluate("urn:fuzz", &ctx);
    }
});
