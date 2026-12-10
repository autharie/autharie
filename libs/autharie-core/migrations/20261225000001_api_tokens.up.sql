CREATE TABLE api_tokens (
    id              UUID        PRIMARY KEY,
    organisation_id UUID        NOT NULL REFERENCES organisations (id) ON DELETE CASCADE,
    name            TEXT        NOT NULL,
    role_id         UUID        NOT NULL REFERENCES roles (id) ON DELETE CASCADE,
    created_by      UUID        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    secret_hash     BYTEA       NOT NULL UNIQUE,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at      TIMESTAMPTZ,
    last_used_at    TIMESTAMPTZ,
    revoked_at      TIMESTAMPTZ,

    CONSTRAINT api_tokens_hash_is_sha256 CHECK (octet_length(secret_hash) = 32),
    CONSTRAINT api_tokens_name_length CHECK (char_length(name) BETWEEN 1 AND 64)
);

CREATE UNIQUE INDEX api_tokens_active_name
    ON api_tokens (organisation_id, name)
    WHERE revoked_at IS NULL;

CREATE INDEX api_tokens_by_organisation
    ON api_tokens (organisation_id, created_at DESC);

CREATE FUNCTION api_tokens_revoke_with_organisation() RETURNS trigger AS $$
BEGIN
    UPDATE api_tokens
    SET revoked_at = now()
    WHERE organisation_id = NEW.id AND revoked_at IS NULL;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER api_tokens_revoke_on_organisation_delete
    AFTER UPDATE OF deleted_at ON organisations
    FOR EACH ROW
    WHEN (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL)
    EXECUTE FUNCTION api_tokens_revoke_with_organisation();
