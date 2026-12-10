CREATE TABLE auth_pages (
    deployment_id UUID        NOT NULL REFERENCES deployments (id) ON DELETE CASCADE,
    realm         TEXT        NOT NULL,
    page_type     TEXT        NOT NULL,
    document      JSONB       NOT NULL,
    version       BIGINT      NOT NULL DEFAULT 1,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),

    PRIMARY KEY (deployment_id, realm, page_type),
    CONSTRAINT auth_pages_version_is_positive CHECK (version >= 1)
);

CREATE FUNCTION auth_pages_release_with_deployment() RETURNS trigger AS $$
BEGIN
    DELETE FROM auth_pages WHERE deployment_id = NEW.id;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER auth_pages_release_on_soft_delete
    AFTER UPDATE OF deleted_at ON deployments
    FOR EACH ROW
    WHEN (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL)
    EXECUTE FUNCTION auth_pages_release_with_deployment();
