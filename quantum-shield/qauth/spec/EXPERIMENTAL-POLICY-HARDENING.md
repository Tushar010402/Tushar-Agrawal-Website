# Experimental policy and HTTP hardening

Policy parsing rejects unknown fields, unsupported inheritance/default-allow, and unsupported holiday/non-UTC/relationship semantics. Matching explicit deny rules override allow priorities. IP conditions use real IPv4/IPv6 prefix lengths and require trusted IP/geography evidence. MFA method and age checks require verified MFA and valid timestamps. Missing signed custom attributes fail closed. Resource gate checks policy issuer against the authenticated token issuer. The owner relationship is supported only with trusted resource ownership context. A complete relationship service, policy version lifecycle and a full semantic conformance audit remain release gates. Existing policy examples may need explicit migration.

The HTTP reference service rejects wrong methods, query variants of fixed routes, and non-JSON token/code requests. It requires a read-write database connection and verifies all configured host addresses are loopback for explicit development-only non-TLS mode. Production TLS edge and authenticated database configuration remain required.

## Versioned policy lifecycle (migration 0009, 2026-12-14)

A policy is identified by its registration `(tenant, issuer, policy_ref)`, where `policy_ref` is the `pol` claim in tokens and the `id` inside the document. Its lifecycle:

1. **Publish.** `qauth-admin publish-policy {policy_ref, document}`:
   - The document is statically validated by `Policy::parse_validated`. It refuses inheritance, default-allow, implicit allow, unknown fields, non-UTC timezones, holiday rules, invalid times, days, CIDRs or regular expressions, unsupported relationships, non-positive MFA ages, empty validity windows, rules without resources or actions, empty rule lists, a mismatched id or issuer, and documents over 256 KiB.
   - The exact validated text is stored as the next immutable version, inactive, with its SHA-256.
2. **Review.** `qauth-admin get-policy {policy_ref, version}` returns the exact stored document and digest.
3. **Activate.** `qauth-admin activate-policy {policy_ref, version, document_sha256}`:
   - The digest must match the stored document, so operators activate exactly the bytes they reviewed.
   - Activating an earlier version is a **rollback** and is audited as `rollback_policy`.
4. **Enforce.** With `QAUTH_POLICY_SOURCE=database`, `qauth-http` reads only the active versions, through the resource role's `active_policies` function:
   - **Refresh:** every `QAUTH_POLICY_REFRESH_SECONDS` (default 5).
   - **Integrity:** each document's SHA-256 is rechecked and it is re-validated. A version that fails is not loaded, so requests under it are **denied** (never evaluated with ignored conditions).
   - **Outage:** if the database cannot be read, the last snapshot is used only up to `QAUTH_POLICY_MAX_STALE_SECONDS` (default 30); after that, 503.
   - **File source:** the default `file` source applies the same validator to the single file at startup.

**Semantics for live grants.** Tokens carry the policy reference, not a version. Every request is evaluated against the version active at that moment, so tightening or loosening applies to all live grants within the refresh interval, without reissuing tokens. Revoking access for specific users remains revocation (grant, subject, client or application withdrawal), not policy.

**Safety properties:**
- Published versions cannot be updated, deleted or truncated, even by the schema owner.
- The admin role cannot write the activation table directly.
- The resource role cannot read version history or publish.
- Every publication, activation and rollback is audited with its digest.

**Evidence (development run, PostgreSQL 14, not qualification):**
- `tests/postgres_policy.rs` passes.
- The policy-store unit tests pass, covering refresh, stale-hold and fail-closed behaviour, and tampered or invalid documents.
- `deploy/mac_smoke.py` with `QAUTH_FIXTURE_POLICY_DB=1` tightened a live grant (403) and rolled it back (200) through `qauth-http`.

**Open:**
- **Trusted attribute and relationship sources:** a relationship service and signed attribute providers are not implemented.
- **Multi-person approval for activation:** not implemented.
- **Per-policy staged rollout and canaries:** not implemented.

