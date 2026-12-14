# Experimental hybrid request gate (v3)

This development increment adds rust/src/request.rs. It is not an HTTP server, production state implementation, release, or security certification.

Issue tokens with QTokenBuilder::hybrid_client(&client_public_keys) and an authenticated tenant claim. Create independently generated client hybrid keys; never share issuer signing keys. The gate requires both client signature components, token integrity/type and claims validation, matching tenant, combined client key binding, exact request method/target/body/token binding, bounded proof age, trusted device/IP evidence when binding is present, policy approval, and an authoritative atomic replay/revocation decision. No classical proof fallback is provided by this gate.

The application is responsible for validating actual human identity, tenant routing, canonical HTTP request capture, policy resource/action mapping, trusted context, issuer/key trust and selecting the corresponding tenant-scoped policy engine. A concrete durable RequestSecurityState implementation is not included. Its contract requires atomic replay consumption and current revocation/expiry checks; state unavailability must return an error. Existing low-level and SDK APIs remain experimental and must not be used as an alternative resource authorization path. The in-module state adapter is test-only and does not implement durable revocation.

The current proof wire profile and transport canonicalization are draft and must undergo independent review. Added tests exercise binding, changed requests, tenant isolation, policy denial and replay; they have not been executed here. Verify compilation, known-answer tests, SDK interoperability, parser limits, shared state, race handling and full HTTP integration before any production use.

## Durable state increment

The grant claim is now mandatory: a 128-bit random grant identifier encoded as exactly 32 lowercase hexadecimal characters. Existing v3 tokens without it are rejected by the high-level gate. The optional native postgres-state feature supplies an authoritative adapter backed by registered token IDs and active tenant, subject, client and grant records. See POSTGRES-SECURITY-STATE.md. No identity-service issuance or production connection configuration is provided by this change.
