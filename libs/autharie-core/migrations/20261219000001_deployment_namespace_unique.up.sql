CREATE UNIQUE INDEX idx_deployments_namespace
    ON deployments (namespace)
    WHERE deleted_at IS NULL;
