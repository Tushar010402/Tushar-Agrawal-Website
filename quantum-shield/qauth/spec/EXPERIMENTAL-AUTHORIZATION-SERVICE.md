# Experimental authorization service core

## Implemented boundary

The native Rust AuthorizationService is a trusted backend component, not a public HTTP authorization server. It integrates the v3 token/proof primitives with PostgreSQL state. The 0002 migration adds application registrations, exact redirect/audience/policy registration, enrolled application key mappings, and one-time code records. All are tenant/issuer scoped. Apply after 0001 to disposable staging only.

The service receives a VerifiedAuthorization only from a trusted identity/consent adapter after human authentication, validated authorization transaction, state/nonce/CSRF and enrollment checks. Do not deserialize it from an untrusted request; its Rust type does not verify identity. Registration is privileged administrative provisioning, not an open enrollment endpoint. Exact HTTPS redirects only in this first profile; no wildcards, native custom schemes or arbitrary URL rewriting. Changes to applications/redirects block code issuance/exchange; disabling an application must also revoke associated existing grants/clients using a reviewed control-plane transaction because resource checks do not consult registration tables.

## Flow

1. Client creates a random PKCE verifier and S256 challenge, generates independent hybrid keys, and participates in an authenticated authorization transaction.
2. The trusted backend checks active subject/client/application/redirect/scope records and issues a 256-bit random code, stored only as a domain-separated digest. It expires after at most 60 seconds.
3. Client submits code, verifier, original application ID and exact redirect URI plus purpose-separated hybrid proof. The proof includes the canonical semantic fields, tenant, issuer, configured endpoint and code digest; it is not a general HTTP message signature. Bind the configured endpoint to the actual route. Never log code or verifier. HTTP parsing must reject duplicate parameters.
4. Verify both signatures and freshness, lock the code and related registration rows, check S256 and expiry against database time, create a grant and 10-minute encrypted access token. In one transaction, consume the code, persist the grant and register the issued token identifier and exact signed timestamps. Return the token only after commit. An uncertain commit must never cause re-delivery; restart the authorization transaction.
5. Resource requests go through the existing hybrid authorization gate and durable state adapter.

## Remaining work / operational limits

The HTTP endpoints, OIDC/passkey integration, state/nonce and CSRF session handling, enrollment proof ceremony, approval and consent UX, refresh-token rotation, logout/revoke APIs, tenant policy lifecycle, least-privilege issuance role migrations, connection pooling and TLS provisioning are not included. Do not deploy as an OAuth/OIDC server. The issuance service needs restricted reads/row locks, inserts to authorization_codes, grants and issued_tokens, and update of consumed_at only; review PostgreSQL row-lock privileges and separate the issuance role from resource execution and administrative registration roles. Never grant resource role table writes or owner credentials. No access/refresh token should be published or returned via logs or URLs; authorization-code redirects require secure callback handling and no-referrer policies. No raw code/verifier is stored in SQL. Memory zeroization is best-effort, not a verified protection for every intermediate/library allocation.

Tests cover RFC 7636's published S256 vector, input bounds and purpose-bound client proof. Database integration and real conformance tests remain release gates. CI was failing without accessible logs before this increment. No production credentials or services are used.

## Disposable integration fixture

The existing ignored PostgreSQL integration test now applies both migrations and exercises registered redirect enforcement, incorrect PKCE, wrong hybrid keys, concurrent code exchange by two independently connected issuer workers, durable token registration, authorization through the real resource gate, grant revocation, and expired-code rejection. It still requires a fresh database named qauth_test. No claim is made that tests have passed; the CI workflow must produce evidence. The fixture uses synthetic identity and owner connections for issuance only; production issuance-role isolation remains unverified.

## Session lifecycle increment

Migration 0003 adds grant session metadata and digest-only rotating 256-bit refresh credentials. The initial code exchange now returns a refresh secret. A 7-day idle window is capped by the grant's 30-day absolute lifetime. Refresh requires both enrolled client signatures, a fresh operation-specific proof and the current opaque secret. A single PostgreSQL transaction consumes the proof nonce and refresh credential, registers the successor and issues a new access token. A newly authenticated use of a consumed secret revokes the entire grant; exact proof replay does not revoke it. Logout uses a distinct proof purpose, revokes the entire grant and returns no credential. Disabling an application, redirect registration or key enrollment revokes associated grants via migration triggers. Access credentials issued before migration 0003 are not refreshable; experimental reauthorization is required. Use a dedicated trusted issuance worker, never a client-facing database role. Keep consumed digests at least until absolute grant expiry to detect reuse; no automatic retention deletion is enabled yet. No production connection or key material is included. Tests are authored but not executed. HTTP transport and real identity verification are separate gates.
