CREATE TABLE deployment_instance_health (
    deployment_id UUID        PRIMARY KEY REFERENCES deployments(id) ON DELETE CASCADE,
    ready         BOOLEAN     NOT NULL,
    reported_at   TIMESTAMPTZ NOT NULL
);
