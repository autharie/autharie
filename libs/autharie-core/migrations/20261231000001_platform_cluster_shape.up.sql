ALTER TABLE data_planes
    ADD COLUMN node_type TEXT NULL,
    ADD COLUMN min_nodes INTEGER NULL,
    ADD COLUMN max_nodes INTEGER NULL,
    ADD COLUMN volume_gib INTEGER NULL,
    ADD COLUMN pending_shape JSONB NULL,
    ADD COLUMN reshape_failure TEXT NULL,
    ADD COLUMN reshape_claimed_until TIMESTAMPTZ NULL;

UPDATE data_planes
SET node_type = 'DEV1-M',
    min_nodes = 3,
    max_nodes = 10,
    volume_gib = 500
WHERE blueprint = 'launch';

UPDATE data_planes
SET node_type = 'DEV1-M',
    min_nodes = 2,
    max_nodes = 2,
    volume_gib = 40
WHERE blueprint = 'starter';

ALTER TABLE data_planes
    ADD CONSTRAINT data_planes_shape_by_blueprint
        CHECK (
            (blueprint IS NULL
                AND node_type IS NULL
                AND min_nodes IS NULL
                AND max_nodes IS NULL
                AND volume_gib IS NULL)
            OR (blueprint IS NOT NULL
                AND node_type IS NOT NULL
                AND min_nodes IS NOT NULL
                AND max_nodes IS NOT NULL
                AND volume_gib IS NOT NULL
                AND min_nodes >= 1
                AND max_nodes >= min_nodes
                AND volume_gib >= 1)
        );

CREATE INDEX idx_data_planes_pending_shape
    ON data_planes (created_at)
    WHERE pending_shape IS NOT NULL;
