# Experimental envelope v2 migration note

Status: development branch only; no production release.

The Rust token envelope version has changed to 0x02. Legacy 0x01 tokens are rejected; reissue tokens instead of adding a compatibility fallback. The legacy QAUTH-CORE and QTOKEN-FORMAT documents describe the historical design, not a complete description of this development branch. The production architecture roadmap is the authoritative target; the final standardized format and provider selection are still open.

This increment authenticates the full token envelope metadata, uses distinct signature and AEAD transcript domains, validates exact encoded length and bounds payload size. The binary envelope retains its header, two-byte encrypted payload length, nonce/ciphertext/tag, dual signature and proof-binding layout. The current cryptographic provider remains legacy Dilithium3 + Ed25519; this is not a claim of FIPS 204 conformance. Request proofs remain Ed25519 pending hybrid proof design. The Rust protocol version string is 2.0.0-experimental. Go, TypeScript and Python APIs are not asserted compatible with v2.

Process-local proof nonce retention was also hardened. A proof must pass request and signature checks before its nonce is consumed; the nonce remains until the proof's last accepted timestamp. The local cache is bounded, has fail-closed capacity behavior, and cannot be treated as cross-instance replay protection. Configured proof clock skew must be between zero and 300 seconds. Shared replay state, stable time source and unified authorization checks remain release blockers.

Regression tests have been added in token.rs and proof.rs for envelope metadata authentication, malformed and legacy encodings, oversized claims, nonce expiry and invalid proof handling. These are authored tests, not evidence of passing tests. Compile, formatting, CI and independent review must be verified before merge.

No website, master branch, production key, package or deployed service should be changed by this increment.

## Superseding experimental v3 increment

The branch proposes an incompatible 0x03 envelope using pinned pqcrypto-mldsa 0.1.2 (PQClean ML-DSA-65), profile-specific transcript/key ID domains, strict signature sizes and explicit token-purpose validation. Versions 0x01 and 0x02 are not accepted. Generate new issuer keys; do not reuse legacy Dilithium keys. Rust provider dimension and negative tests are added. This is source-level migration only: no FIPS conformance test, independent review or successful compilation has been established. Client request proof remains classical until the hybrid proof gate is implemented. See https://docs.rs/pqcrypto-mldsa/latest/pqcrypto_mldsa/mldsa65/index.html and https://csrc.nist.gov/pubs/fips/204/final.
