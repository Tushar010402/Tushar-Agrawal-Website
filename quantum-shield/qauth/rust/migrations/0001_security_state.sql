-- Experimental QAuth durable authorization state. Apply once with a
-- migration owner to a dedicated database. All timestamps are Unix seconds
-- unless explicitly suffixed _ms. No plaintext credentials or tokens.
BEGIN;
CREATE SCHEMA qauth_security;

CREATE TABLE qauth_security.scopes (
    tenant text NOT NULL CHECK (length(tenant) BETWEEN 1 AND 128),
    issuer text NOT NULL CHECK (length(issuer) BETWEEN 1 AND 512),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer)
);
CREATE TABLE qauth_security.subjects (
    tenant text NOT NULL,
    issuer text NOT NULL,
    subject bytea NOT NULL CHECK (octet_length(subject) BETWEEN 1 AND 256),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer, subject),
    FOREIGN KEY (tenant, issuer) REFERENCES qauth_security.scopes
);
CREATE TABLE qauth_security.clients (
    tenant text NOT NULL,
    issuer text NOT NULL,
    client_id bytea NOT NULL CHECK (octet_length(client_id) = 32),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer, client_id),
    FOREIGN KEY (tenant, issuer) REFERENCES qauth_security.scopes
);
CREATE TABLE qauth_security.grants (
    tenant text NOT NULL,
    issuer text NOT NULL,
    grant_id text NOT NULL CHECK (grant_id ~ '^[0-9a-f]{32}$'),
    subject bytea NOT NULL,
    client_id bytea NOT NULL,
    created_at bigint NOT NULL CHECK (created_at >= 0),
    expires_at bigint NOT NULL CHECK (expires_at > created_at),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer, grant_id),
    FOREIGN KEY (tenant, issuer, subject) REFERENCES qauth_security.subjects,
    FOREIGN KEY (tenant, issuer, client_id) REFERENCES qauth_security.clients
);
CREATE TABLE qauth_security.issued_tokens (
    tenant text NOT NULL,
    issuer text NOT NULL,
    revocation_id bytea NOT NULL CHECK (octet_length(revocation_id) = 16),
    grant_id text NOT NULL,
    issued_at bigint NOT NULL CHECK (issued_at >= 0),
    not_before bigint NOT NULL CHECK (not_before >= issued_at),
    expires_at bigint NOT NULL CHECK (expires_at > not_before),
    active boolean NOT NULL DEFAULT true,
    PRIMARY KEY (tenant, issuer, revocation_id),
    FOREIGN KEY (tenant, issuer, grant_id) REFERENCES qauth_security.grants
);
CREATE INDEX issued_tokens_grant_idx
    ON qauth_security.issued_tokens (tenant, issuer, grant_id);
CREATE INDEX grants_subject_idx ON qauth_security.grants (tenant, issuer, subject);
CREATE INDEX grants_client_idx ON qauth_security.grants (tenant, issuer, client_id);

CREATE TABLE qauth_security.proof_nonces (
    tenant text NOT NULL,
    issuer text NOT NULL,
    client_id bytea NOT NULL,
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 16),
    expires_at_ms bigint NOT NULL CHECK (expires_at_ms >= 0),
    PRIMARY KEY (tenant, issuer, client_id, nonce),
    FOREIGN KEY (tenant, issuer, client_id) REFERENCES qauth_security.clients
);
CREATE INDEX proof_nonces_expiry_idx ON qauth_security.proof_nonces (expires_at_ms);

-- The resource role must only EXECUTE this function. It must not be able to
-- create grants, issue token records, enable subjects, delete nonces or change
-- the function. The dedicated non-login owner owns this schema and function.
-- All identifiers are schema-qualified; the function has a fixed search path.
CREATE FUNCTION qauth_security.authorize_request(
    p_tenant text, p_issuer text, p_subject bytea, p_grant text,
    p_rid bytea, p_iat bigint, p_nbf bigint, p_exp bigint,
    p_client bytea, p_nonce bytea, p_proof_ts bigint, p_proof_exp bigint
) RETURNS boolean
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, qauth_security
AS $$
DECLARE
    v_grant_exp bigint;
    v_now_ms bigint;
    v_now_s bigint;
    v_inserted bigint;
BEGIN
    IF p_tenant IS NULL OR p_issuer IS NULL OR p_subject IS NULL
        OR p_grant IS NULL OR p_rid IS NULL OR p_iat IS NULL
        OR p_nbf IS NULL OR p_exp IS NULL OR p_client IS NULL
        OR p_nonce IS NULL OR p_proof_ts IS NULL OR p_proof_exp IS NULL
        OR octet_length(p_rid) <> 16 OR octet_length(p_client) <> 32
        OR octet_length(p_nonce) <> 16 OR p_proof_ts < 0
        OR p_proof_exp < p_proof_ts
        OR p_proof_exp - p_proof_ts <> 60000
        OR p_iat < 0 OR p_nbf < p_iat OR p_exp <= p_nbf THEN
        RETURN false;
    END IF;

    -- Shared row locks serialize authorization with changes to the
    -- corresponding active flags. Revocation is an UPDATE, never a
    -- best-effort cache event. The issued-token row is an allowlist.
    SELECT g.expires_at INTO v_grant_exp
    FROM qauth_security.issued_tokens AS t
    JOIN qauth_security.grants AS g USING (tenant, issuer, grant_id)
    JOIN qauth_security.subjects AS s
        ON (s.tenant, s.issuer, s.subject) = (g.tenant, g.issuer, g.subject)
    JOIN qauth_security.clients AS c
        ON (c.tenant, c.issuer, c.client_id) = (g.tenant, g.issuer, g.client_id)
    JOIN qauth_security.scopes AS a
        ON (a.tenant, a.issuer) = (g.tenant, g.issuer)
    WHERE t.tenant = p_tenant AND t.issuer = p_issuer
        AND t.revocation_id = p_rid AND t.grant_id = p_grant
        AND g.subject = p_subject AND g.client_id = p_client
        AND t.issued_at = p_iat AND t.not_before = p_nbf AND t.expires_at = p_exp
        AND t.issued_at >= g.created_at AND t.expires_at <= g.expires_at
        AND t.active AND g.active AND s.active AND c.active AND a.active
    FOR SHARE OF t, g, s, c, a;

    IF NOT FOUND THEN RETURN false; END IF;
    -- Use the database clock AFTER obtaining locks, not transaction start time.
    v_now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint;
    v_now_s := v_now_ms / 1000;
    IF v_now_s < p_iat OR v_now_s < p_nbf OR v_now_s >= p_exp
        OR v_now_s >= v_grant_exp
        OR p_proof_ts > v_now_ms + 60000 OR v_now_ms > p_proof_exp THEN
        RETURN false;
    END IF;

    INSERT INTO qauth_security.proof_nonces
        (tenant, issuer, client_id, nonce, expires_at_ms)
    VALUES (p_tenant, p_issuer, p_client, p_nonce, p_proof_exp)
    ON CONFLICT (tenant, issuer, client_id, nonce) DO NOTHING;
    GET DIAGNOSTICS v_inserted = ROW_COUNT;
    -- Unique index waits may outlive the proof's valid time. Deny in that
    -- case; retaining a consumed nonce is conservative and safe.
    v_now_ms := floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint;
    v_now_s := v_now_ms / 1000;
    RETURN v_inserted = 1 AND v_now_ms <= p_proof_exp
        AND p_proof_ts <= v_now_ms + 60000 AND v_now_s >= p_nbf
        AND v_now_s >= p_iat AND v_now_s < p_exp AND v_now_s < v_grant_exp;
END;
$$;

REVOKE ALL ON SCHEMA qauth_security FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA qauth_security FROM PUBLIC;
REVOKE ALL ON FUNCTION qauth_security.authorize_request(
    text,text,bytea,text,bytea,bigint,bigint,bigint,bytea,bytea,bigint,bigint
) FROM PUBLIC;
COMMIT;
