-- Signed, one-time trusted identity handoff. Apply after 0003.
BEGIN;
CREATE TABLE qauth_security.identity_assertion_replays (
    tenant text NOT NULL,
    issuer text NOT NULL,
    adapter_id bytea NOT NULL CHECK (octet_length(adapter_id)=32),
    assertion_id bytea NOT NULL CHECK (octet_length(assertion_id)=16),
    expires_at bigint NOT NULL CHECK (expires_at>=0),
    PRIMARY KEY (tenant,issuer,adapter_id,assertion_id),
    FOREIGN KEY (tenant,issuer) REFERENCES qauth_security.scopes
);
CREATE INDEX identity_assertion_expiry_idx
ON qauth_security.identity_assertion_replays(expires_at);
REVOKE ALL ON qauth_security.identity_assertion_replays FROM PUBLIC;
COMMIT;
