-- Restricted row-lock privileges and irreversible revocation flags.
BEGIN;
ALTER TABLE qauth_security.scopes ADD COLUMN lock_marker boolean NOT NULL DEFAULT false;
ALTER TABLE qauth_security.subjects ADD COLUMN lock_marker boolean NOT NULL DEFAULT false;
ALTER TABLE qauth_security.clients ADD COLUMN lock_marker boolean NOT NULL DEFAULT false;
ALTER TABLE qauth_security.applications ADD COLUMN lock_marker boolean NOT NULL DEFAULT false;
ALTER TABLE qauth_security.application_redirects ADD COLUMN lock_marker boolean NOT NULL DEFAULT false;
ALTER TABLE qauth_security.enrolled_application_keys ADD COLUMN lock_marker boolean NOT NULL DEFAULT false;

CREATE FUNCTION qauth_security.no_reactivation()
RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog AS $$
BEGIN
    IF NOT OLD.active AND NEW.active THEN
        RAISE EXCEPTION 'revoked identifiers cannot be reactivated';
    END IF;
    RETURN NEW;
END;
$$;
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['scopes','subjects','clients','grants','issued_tokens',
        'applications','application_redirects','enrolled_application_keys']
    LOOP
        EXECUTE format(
            'CREATE TRIGGER no_reactivation BEFORE UPDATE OF active ON qauth_security.%I FOR EACH ROW EXECUTE FUNCTION qauth_security.no_reactivation()',
            t
        );
    END LOOP;
END;
$$;
REVOKE ALL ON FUNCTION qauth_security.no_reactivation() FROM PUBLIC;
COMMIT;
