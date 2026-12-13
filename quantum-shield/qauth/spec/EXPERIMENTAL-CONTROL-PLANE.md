# Experimental operator control plane (migration 0007)

Status: experimental, development-run evidence only (see HANDOFF.md ledger). Not independently reviewed.

## Scope

Registration, client-key enrollment and one-way withdrawal for one tenant/issuer scope:

- the scope itself;
- subjects (identifiers mapped by the trusted identity adapter);
- applications;
- exact redirect / audience / policy registrations;
- client keys, enrolled per application;
- grants.

Out of scope: policy authoring and versioning, key rotation ceremonies, tenant self-service, consent UI and any network administration API.

## Trust boundary

There is **no HTTP administration endpoint**. Operators run `qauth-admin` (feature `postgres-tls`) with a database login whose only membership is `qauth_admin_runtime`:

- Database authentication (verified TLS plus credentials, or the deployment's stronger mechanism) is the operator authentication.
- `qauth_admin_runtime` has USAGE on the schema and EXECUTE on six `SECURITY DEFINER` functions. It has no table privileges, cannot call the internal `audit` helper and cannot read the audit log.
- Operator separation of duties, MFA and approval workflows belong to how logins are issued (for example short-lived database credentials from a secrets broker). QAuth does not implement them.

## Functions

| Function | Effect | Validation in the database |
|---|---|---|
| `admin_create_scope(tenant, issuer)` | Insert scope | Tenant `[A-Za-z0-9._:-]{1,128}`; issuer HTTPS, no userinfo or fragment, ≤ 512 |
| `admin_create_subject(tenant, issuer, subject)` | Insert subject | 1–256 bytes (table check) |
| `admin_create_application(tenant, issuer, app)` | Insert application | `[A-Za-z0-9._~-]{1,128}`, the same rule as code issuance |
| `admin_add_redirect(tenant, issuer, app, redirect, audience, policy)` | Insert an exact registration | Redirect: HTTPS, or RFC 8252 loopback IP (`http://127.0.0.1:port`, `http://[::1]:port`); no fragment or userinfo; `localhost` is refused. Audience: HTTPS. Policy: `[A-Za-z0-9._:/-]+`, ≤ 512 |
| `admin_enroll_client_key(tenant, issuer, app, key_id, nonce, proof_exp_ms)` | Insert client, consume proof nonce, insert enrollment | Application active; proof window ≤ 120 s; nonce unused and not below the retention watermark |
| `admin_withdraw(kind, tenant, issuer, key jsonb)` | Set `active = false` on exactly one row | Raises unless exactly one active row matched |

Withdrawal kinds are `scope`, `subject`, `client`, `application`, `redirect`, `client_key` and `grant`. Migration 0005 makes withdrawal irreversible. Withdrawing an application, a redirect registration or a key enrollment revokes the related grants in the same transaction (0003 triggers). Withdrawing a scope, subject or client stops authorization through the joins in `authorize_request` and in code issuance.

## Key enrollment proof of possession

A key is enrolled only if the client proves it holds **both** private keys:

1. The client (native engine op `enrollment_proof`, exposed by every SDK wrapper's generic `call`) signs a hybrid request proof:
   - purpose `QAuth/key-enrollment/v3`;
   - method `POST`;
   - target: the exact issuer URI;
   - body: length-prefixed `tenant ‖ issuer ‖ application_id`.

   The key ID is part of every hybrid proof transcript.
2. `qauth-admin enroll-key` checks:
   - the public keys are canonical base64url;
   - both signatures verify;
   - the purpose, scope and application match;
   - the timestamp is within ±60 s.
3. The database consumes the proof nonce in the enrollment transaction, so a proof is single use.
4. A key ID that was ever enrolled (even if later withdrawn) cannot be enrolled again, because of the primary key and the no-reactivation rule. Rotation means enrolling a new key.

The database cannot verify ML-DSA signatures, so a holder of `qauth_admin_runtime` who calls `admin_enroll_client_key` directly bypasses step 2. Grant that role only to the `qauth-admin` operator path.

## Audit

`qauth_security.audit_events` is append-only: `BEFORE UPDATE OR DELETE` and `BEFORE TRUNCATE` triggers raise, even for the schema owner. Dropping the triggers needs DDL rights; protect those and ship the log off-host.

- One row per successful change.
- The actor is `session_user`, the database login, which `SET ROLE` cannot change.
- Subject identifiers are recorded only as SHA-256 digests.
- There is no read API and no audit retention policy yet.

## Evidence (development run, 2026-12-14, PostgreSQL 14, not qualification)

`tests/postgres_admin.rs` passes. It covers:

- validation refusals (fragment, userinfo, `localhost`, non-HTTPS audience, bad application ID);
- refused enrollment: wrong application, impostor key, replayed proof, re-enrolling a withdrawn key, enrolling into a withdrawn application;
- grant revocation on key withdrawal;
- errors on double or unknown withdrawal;
- no direct table, audit or helper access for the admin role;
- the exact audit sequence, actor and subject redaction;
- append-only enforcement against the owner.

`deploy/mac_smoke.py` now performs all registration, enrollment and withdrawal through `qauth-admin` and the client's `enrollment_proof`, and checks that a replayed enrollment proof is refused. It passed through the Python, Go and TypeScript wrappers.
