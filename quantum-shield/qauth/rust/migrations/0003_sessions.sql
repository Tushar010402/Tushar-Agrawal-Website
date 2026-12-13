-- Session and refresh lifecycle. Apply after 0002.
BEGIN;
CREATE TABLE qauth_security.grant_sessions (
    tenant text NOT NULL,
    issuer text NOT NULL,
    grant_id text NOT NULL,
    application_id text NOT NULL,
    redirect_uri text NOT NULL,
    audience text NOT NULL,
    policy_ref text NOT NULL,
    idle_expires_at bigint NOT NULL CHECK (idle_expires_at >= 0),
    PRIMARY KEY (tenant,issuer,grant_id),
    FOREIGN KEY (tenant,issuer,grant_id) REFERENCES qauth_security.grants,
    FOREIGN KEY (tenant,issuer,application_id,redirect_uri,audience,policy_ref)
        REFERENCES qauth_security.application_redirects
);
CREATE TABLE qauth_security.refresh_secrets (
    tenant text NOT NULL,
    issuer text NOT NULL,
    secret_digest bytea NOT NULL CHECK (octet_length(secret_digest)=32),
    grant_id text NOT NULL,
    issued_at bigint NOT NULL CHECK (issued_at >= 0),
    expires_at bigint NOT NULL CHECK (expires_at > issued_at),
    consumed_at bigint CHECK (consumed_at >= issued_at AND consumed_at < expires_at),
    PRIMARY KEY (tenant,issuer,secret_digest),
    FOREIGN KEY (tenant,issuer,grant_id) REFERENCES qauth_security.grant_sessions
);
-- There is exactly one unconsumed refresh secret per grant.
CREATE UNIQUE INDEX refresh_current_per_grant
    ON qauth_security.refresh_secrets(tenant,issuer,grant_id) WHERE consumed_at IS NULL;
CREATE INDEX refresh_grant_idx ON qauth_security.refresh_secrets(tenant,issuer,grant_id);
REVOKE ALL ON qauth_security.grant_sessions,qauth_security.refresh_secrets FROM PUBLIC;

-- Registration withdrawal also invalidates existing grants in the same
-- transaction. UPDATE locks conflict with resource authorization's shared lock.
CREATE FUNCTION qauth_security.revoke_application_grants()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    IF OLD.active AND NOT NEW.active THEN
        UPDATE qauth_security.grants g SET active=false
        FROM qauth_security.grant_sessions s
        WHERE (g.tenant,g.issuer,g.grant_id)=(s.tenant,s.issuer,s.grant_id)
          AND s.tenant=OLD.tenant AND s.issuer=OLD.issuer
          AND s.application_id=OLD.application_id;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER revoke_application_grants
AFTER UPDATE OF active ON qauth_security.applications
FOR EACH ROW EXECUTE FUNCTION qauth_security.revoke_application_grants();

CREATE FUNCTION qauth_security.revoke_redirect_grants()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    IF OLD.active AND NOT NEW.active THEN
        UPDATE qauth_security.grants g SET active=false
        FROM qauth_security.grant_sessions s
        WHERE (g.tenant,g.issuer,g.grant_id)=(s.tenant,s.issuer,s.grant_id)
          AND (s.tenant,s.issuer,s.application_id,s.redirect_uri,s.audience,s.policy_ref)
             =(OLD.tenant,OLD.issuer,OLD.application_id,OLD.redirect_uri,OLD.audience,OLD.policy_ref);
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER revoke_redirect_grants
AFTER UPDATE OF active ON qauth_security.application_redirects
FOR EACH ROW EXECUTE FUNCTION qauth_security.revoke_redirect_grants();

CREATE FUNCTION qauth_security.revoke_enrollment_grants()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, qauth_security AS $$
BEGIN
    IF OLD.active AND NOT NEW.active THEN
        UPDATE qauth_security.grants g SET active=false
        WHERE g.tenant=OLD.tenant AND g.issuer=OLD.issuer AND g.client_id=OLD.client_id;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER revoke_enrollment_grants
AFTER UPDATE OF active ON qauth_security.enrolled_application_keys
FOR EACH ROW EXECUTE FUNCTION qauth_security.revoke_enrollment_grants();

REVOKE ALL ON FUNCTION qauth_security.revoke_application_grants() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.revoke_redirect_grants() FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.revoke_enrollment_grants() FROM PUBLIC;
COMMIT;
