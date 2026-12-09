CREATE TABLE custom_domains (
    id              UUID        PRIMARY KEY,
    deployment_id   UUID        NOT NULL REFERENCES deployments (id) ON DELETE CASCADE,
    name            TEXT        NOT NULL,
    token           TEXT        NOT NULL,
    status          TEXT        NOT NULL DEFAULT 'pending',
    last_checked_at TIMESTAMPTZ,
    last_error      TEXT,
    verified_at     TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT custom_domains_status_is_known
        CHECK (status IN ('pending', 'verified')),
    CONSTRAINT custom_domains_name_is_normalised
        CHECK (name = lower(name) AND char_length(name) BETWEEN 3 AND 253),
    CONSTRAINT custom_domains_verified_at_matches_status
        CHECK ((status = 'verified') = (verified_at IS NOT NULL))
);

CREATE UNIQUE INDEX idx_custom_domains_name
    ON custom_domains (name);

CREATE INDEX idx_custom_domains_deployment
    ON custom_domains (deployment_id, created_at, id);

CREATE FUNCTION custom_domains_release_with_deployment() RETURNS trigger AS $$
BEGIN
    DELETE FROM custom_domains WHERE deployment_id = NEW.id;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER custom_domains_release_on_soft_delete
    AFTER UPDATE OF deleted_at ON deployments
    FOR EACH ROW
    WHEN (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL)
    EXECUTE FUNCTION custom_domains_release_with_deployment();
