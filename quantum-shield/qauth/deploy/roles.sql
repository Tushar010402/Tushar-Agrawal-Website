-- Apply with schema owner AFTER migrations 0001-0007.
-- The database administrator must create qauth_issuer_runtime,
-- qauth_resource_runtime, qauth_retention_runtime and qauth_admin_runtime as
-- distinct NOLOGIN, NOSUPERUSER group roles.
-- Use separate LOGIN roles with only the corresponding group membership.
-- Do not use the migration owner or a superuser for runtime connections.
BEGIN;
GRANT USAGE ON SCHEMA qauth_security TO qauth_issuer_runtime,qauth_resource_runtime;
GRANT EXECUTE ON FUNCTION qauth_security.authorize_request(
    text,text,bytea,text,bytea,bigint,bigint,bigint,bytea,bytea,bigint,bigint
) TO qauth_resource_runtime;

GRANT SELECT ON qauth_security.scopes,qauth_security.subjects,qauth_security.clients,
    qauth_security.applications,qauth_security.application_redirects,
    qauth_security.enrolled_application_keys TO qauth_issuer_runtime;
-- PostgreSQL row-locking SELECT requires UPDATE privilege on a column.
-- This column has no authorization semantics; registration flags and
-- key/identity/redirect fields remain non-writable by the issuance worker.
GRANT UPDATE(lock_marker) ON qauth_security.scopes,qauth_security.subjects,
    qauth_security.clients,qauth_security.applications,
    qauth_security.application_redirects,qauth_security.enrolled_application_keys
    TO qauth_issuer_runtime;
GRANT SELECT,INSERT ON qauth_security.authorization_codes,qauth_security.grants,
    qauth_security.issued_tokens,qauth_security.grant_sessions,
    qauth_security.refresh_secrets,qauth_security.proof_nonces,
    qauth_security.identity_assertion_replays TO qauth_issuer_runtime;
GRANT UPDATE(consumed_at) ON qauth_security.authorization_codes,
    qauth_security.refresh_secrets TO qauth_issuer_runtime;
GRANT UPDATE(active) ON qauth_security.grants TO qauth_issuer_runtime;
GRANT UPDATE(idle_expires_at) ON qauth_security.grant_sessions TO qauth_issuer_runtime;
-- Retention: EXECUTE only. No table privileges; the function enforces the
-- margin floor, clock check and deletion watermark (migration 0006).
GRANT USAGE ON SCHEMA qauth_security TO qauth_retention_runtime;
GRANT EXECUTE ON FUNCTION qauth_security.purge_expired_state(integer,integer)
    TO qauth_retention_runtime;
-- Operator control plane (migration 0007): audited functions only. No table
-- privileges; the audit table is append-only and not readable by this role.
GRANT USAGE ON SCHEMA qauth_security TO qauth_admin_runtime;
GRANT EXECUTE ON FUNCTION
    qauth_security.admin_create_scope(text,text),
    qauth_security.admin_create_subject(text,text,bytea),
    qauth_security.admin_create_application(text,text,text),
    qauth_security.admin_add_redirect(text,text,text,text,text,text),
    qauth_security.admin_enroll_client_key(text,text,text,bytea,bytea,bigint),
    qauth_security.admin_withdraw(text,text,text,jsonb)
    TO qauth_admin_runtime;
COMMIT;
