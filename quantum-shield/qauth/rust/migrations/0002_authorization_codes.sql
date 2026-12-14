-- Trusted authorization-service state. Apply after 0001; no public writes.
BEGIN;

CREATE TABLE qauth_security.applications (
    tenant text NOT NULL,
    issuer text NOT NULL,
    application_id text NOT NULL CHECK (length(application_id) BETWEEN 1 AND 128),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer, application_id),
    FOREIGN KEY (tenant, issuer) REFERENCES qauth_security.scopes
);
CREATE TABLE qauth_security.application_redirects (
    tenant text NOT NULL,
    issuer text NOT NULL,
    application_id text NOT NULL,
    redirect_uri text NOT NULL CHECK (length(redirect_uri) BETWEEN 1 AND 2048),
    audience text NOT NULL CHECK (length(audience) BETWEEN 1 AND 512),
    policy_ref text NOT NULL CHECK (length(policy_ref) BETWEEN 1 AND 512),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer, application_id, redirect_uri, audience, policy_ref),
    FOREIGN KEY (tenant, issuer, application_id) REFERENCES qauth_security.applications
);
CREATE TABLE qauth_security.enrolled_application_keys (
    tenant text NOT NULL,
    issuer text NOT NULL,
    client_id bytea NOT NULL,
    application_id text NOT NULL,
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer, client_id),
    UNIQUE (tenant, issuer, client_id, application_id),
    FOREIGN KEY (tenant, issuer, client_id) REFERENCES qauth_security.clients,
    FOREIGN KEY (tenant, issuer, application_id) REFERENCES qauth_security.applications
);

CREATE TABLE qauth_security.authorization_codes (
    tenant text NOT NULL,
    issuer text NOT NULL,
    code_digest bytea NOT NULL CHECK (octet_length(code_digest) = 32),
    application_id text NOT NULL,
    redirect_uri text NOT NULL,
    audience text NOT NULL,
    policy_ref text NOT NULL,
    subject bytea NOT NULL,
    client_id bytea NOT NULL,
    challenge bytea NOT NULL CHECK (octet_length(challenge) = 32),
    created_at bigint NOT NULL CHECK (created_at >= 0),
    expires_at bigint NOT NULL CHECK (expires_at > created_at AND expires_at - created_at <= 60),
    consumed_at bigint CHECK (consumed_at >= created_at AND consumed_at < expires_at),
    PRIMARY KEY (tenant, issuer, code_digest),
    FOREIGN KEY (tenant, issuer, subject) REFERENCES qauth_security.subjects,
    FOREIGN KEY (tenant, issuer, client_id, application_id)
        REFERENCES qauth_security.enrolled_application_keys (tenant, issuer, client_id, application_id),
    FOREIGN KEY (tenant, issuer, application_id, redirect_uri, audience, policy_ref)
        REFERENCES qauth_security.application_redirects
);
CREATE INDEX authorization_codes_expiry_idx ON qauth_security.authorization_codes (expires_at);
REVOKE ALL ON qauth_security.applications,
    qauth_security.application_redirects,
    qauth_security.enrolled_application_keys,
    qauth_security.authorization_codes FROM PUBLIC;
COMMIT;
