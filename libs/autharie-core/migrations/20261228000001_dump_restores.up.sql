-- One row per ask to put a nightly dump back in place. The data plane answers
-- later, so a row is born 'requested' and settles once.
CREATE TABLE dump_restores (
    id            UUID        PRIMARY KEY,
    deployment_id UUID        NOT NULL REFERENCES deployments (id) ON DELETE CASCADE,
    dump          TEXT        NOT NULL,
    status        TEXT        NOT NULL CHECK (status IN ('requested', 'succeeded', 'failed')),
    reason        TEXT,
    requested_by  UUID,
    requested_at  TIMESTAMPTZ NOT NULL,
    finished_at   TIMESTAMPTZ
);

-- At most one restore in flight per deployment, enforced where racing
-- requests cannot get around it.
CREATE UNIQUE INDEX dump_restores_one_in_flight
    ON dump_restores (deployment_id)
    WHERE status = 'requested';

CREATE INDEX dump_restores_latest
    ON dump_restores (deployment_id, requested_at DESC);

CREATE INDEX dump_restores_requested_at
    ON dump_restores (requested_at)
    WHERE status = 'requested';
