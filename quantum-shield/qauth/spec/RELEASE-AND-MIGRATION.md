# Release gates and migration plan (QAuth v3)

## Status

The development candidate is on branch `qauth/security-hardening-20261213` (see `HANDOFF.md` for the exact commit). **Not released, not deployed, not qualified.** Publishing scripts refuse to run (`scripts/release.sh` guard).

## Gates before any release (all required)

| Gate | Evidence required | Status at this commit |
|---|---|---|
| G1 Builds | Clean `--locked` builds on macOS (Intel and Apple Silicon), Linux and Windows for the supported features; MSRV verified | Dev Mac (x86_64) only |
| G2 Tests | CI green: unit, property, vectors, all PostgreSQL integration tests (PG16), SDK suites | CI blocked by the GitHub billing lock; dev runs pass on PG14 |
| G3 Formal Mac qualification | `QAUTH_RUN_DISPOSABLE_FIXTURE=1 bash deploy/mac-validation.sh`, plus `QAUTH_RUN_KEYCLOAK_FIXTURE=1`, with the evidence template completed | Not run (owner-initiated) |
| G4 Conformance | Published vectors (done for ML-DSA sigVer, Ed25519, XChaCha, PKCE); decision on ML-DSA keyGen/sigGen vectors (provider choice) | Partial; owner decision open |
| G5 Fuzzing | cargo-fuzz campaigns (≥ 24 h per target) with no crashes; corpus kept | Targets compile; not run |
| G6 Performance | Load test with p50/p95/p99, CPU, memory and sizes against OAuth/OIDC + DPoP or mTLS on the same hardware | Micro-benchmarks only (`spec/BENCHMARKS.md`) |
| G7 Recovery | Restore drill with restore fence; key compromise drill; audit-chain verification after restore | Procedures written (`deploy/RUNBOOK.md`); not exercised |
| G8 Independent review | Cryptographic and protocol review of `spec/QAUTH-V3.md` and the implementation; all findings resolved or accepted | Not started |
| G9 Supply chain | cargo-audit clean; reproducible build verified; SBOM (SPDX/CycloneDX); signed provenance | Lockfile and dependency manifest only |
| G10 Owner approval | Written approval to merge, deploy or publish | Not given |

## Versioning

- **Wire profile:** `0x03` (`qauth-v3-experimental`). A future reviewed profile gets a new version byte; there is never a fallback.
- **Crate and SDKs:** stay `0.x` until G1–G10 pass. The native engine, SDK wrappers and protocol are versioned independently (engine digest pinning through `QAUTH_NATIVE_ENGINE_SHA256`).
- **Migrations:** `0001`–`0011` are forward-only. Each new migration is additive and tested on a fresh database plus an upgrade from the previous head.

## Migration from v1 (website, demos, legacy SDKs)

1. **Inventory.** Website copy and demos describe v1 claims (for example "replaces OAuth/JWT"). The roadmap forbids unsupported superiority claims. Review those pages in a separate website change; nothing on the live site is changed by this branch.
2. **Coexistence.** v3 rejects v1 tokens, keys and proofs. There is no dual-stack validator. Deployments issue only v3 and require clients to re-enroll.
3. **Clients.** Native and server clients move to the v3 wrappers plus the native engine. Browser apps use the OIDC adapter BFF; page script does not hold hybrid keys. The legacy SDK modules stay deprecated and unsupported, and are removed at the first stable release.
4. **Identity.** Map the existing user base to OIDC subjects (`qauth-admin create-oidc-subject`) or enable audited just-in-time provisioning.
5. **Rollout.**
   - A pilot tenant with a dedicated scope.
   - Policy, key and consent lifecycle exercised.
   - Monitoring and alerts live.
   - Restore drill done.
   - Then wider tenants.
   - Rollback: stop the edge routes for v3 and keep the pilot data (audit chain intact) for analysis.

## Qualification evidence

Use `QUALIFICATION-EVIDENCE-TEMPLATE.md` for every formal run.
