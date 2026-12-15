CREATE TABLE deployment_portal_images (
    id            UUID        PRIMARY KEY,
    deployment_id UUID        NOT NULL REFERENCES deployments (id) ON DELETE CASCADE,
    object_key    TEXT        NOT NULL,
    content_type  TEXT        NOT NULL,
    size_bytes    BIGINT      NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT deployment_portal_images_content_type_is_known
        CHECK (content_type IN ('image/png', 'image/jpeg', 'image/webp')),
    CONSTRAINT deployment_portal_images_size_is_positive
        CHECK (size_bytes > 0),
    CONSTRAINT deployment_portal_images_key_is_128_bits_of_hex
        CHECK (object_key ~ '^[0-9a-f]{32}$')
);

CREATE UNIQUE INDEX idx_deployment_portal_images_object_key
    ON deployment_portal_images (object_key);

CREATE INDEX idx_deployment_portal_images_deployment
    ON deployment_portal_images (deployment_id, created_at DESC, id DESC);

CREATE FUNCTION deployment_portal_images_release_with_deployment() RETURNS trigger AS $$
BEGIN
    DELETE FROM deployment_portal_images WHERE deployment_id = NEW.id;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER deployment_portal_images_release_on_soft_delete
    AFTER UPDATE OF deleted_at ON deployments
    FOR EACH ROW
    WHEN (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL)
    EXECUTE FUNCTION deployment_portal_images_release_with_deployment();
