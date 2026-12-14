-- Issuer-key status inside the atomic resource authorization. Apply after 0011.
--
-- Before this migration a resource instance learned of an issuer-key
-- compromise only at its next successful keystore reload
-- (QAUTH_KEYSTORE_RELOAD_SECONDS). A failed reload keeps the previous ring,
-- so an instance that cannot reload kept accepting tokens under a retired
-- key. The formal model (research/formal, configuration kp-local-S3) shows
-- the resulting acceptance after compromise.
--
-- authorize_request_keyed() runs the same transaction as authorize_request()
-- after reading the authoritative key registry (migration 0010) for the key
-- ID taken from the VERIFIED token header. It refuses when the registry marks
-- the key compromised or past its verification window. FOR SHARE on the
-- registry row serializes with admin_record_issuer_key() (FOR UPDATE): once a
-- compromise commits, no later authorization accepts the key on ANY instance,
-- whatever its local keyring holds.
--
-- Key IDs absent from the registry (legacy key-file mode) are not affected:
-- the registry is the compromise deny list, and keystore-mode keys are
-- registered by qauth-keys when generated.
BEGIN;

CREATE FUNCTION qauth_security.authorize_request_keyed(
    p_tenant text, p_issuer text, p_subject bytea, p_grant text,
    p_rid bytea, p_iat bigint, p_nbf bigint, p_exp bigint,
    p_client bytea, p_nonce bytea, p_proof_ts bigint, p_proof_exp bigint,
    p_key_id text
) RETURNS boolean
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, qauth_security
AS $$
DECLARE
    v_compromised boolean;
    v_verify_until bigint;
BEGIN
    IF p_key_id IS NULL OR p_key_id !~ '^[0-9a-f]{64}$' THEN
        RETURN false;
    END IF;
    SELECT k.compromised, k.verify_until INTO v_compromised, v_verify_until
    FROM qauth_security.issuer_keys AS k
    WHERE k.tenant = p_tenant AND k.issuer = p_issuer AND k.key_id = p_key_id
    FOR SHARE;
    IF FOUND AND (v_compromised
        OR floor(extract(epoch FROM clock_timestamp()))::bigint >= v_verify_until) THEN
        RETURN false;
    END IF;
    RETURN coalesce(qauth_security.authorize_request(
        p_tenant, p_issuer, p_subject, p_grant, p_rid, p_iat, p_nbf, p_exp,
        p_client, p_nonce, p_proof_ts, p_proof_exp), false);
END;
$$;

REVOKE ALL ON FUNCTION qauth_security.authorize_request_keyed(
    text,text,bytea,text,bytea,bigint,bigint,bigint,bytea,bytea,bigint,bigint,text
) FROM PUBLIC;
COMMIT;
