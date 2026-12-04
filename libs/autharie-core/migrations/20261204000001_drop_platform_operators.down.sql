CREATE TABLE platform_operators (
    subject     TEXT        PRIMARY KEY,
    rights      TEXT[]      NOT NULL CHECK (cardinality(rights) > 0),
    granted_by  TEXT,
    granted_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
