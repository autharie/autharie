DROP INDEX idx_data_planes_pending_shape;

ALTER TABLE data_planes
    DROP CONSTRAINT data_planes_shape_by_blueprint,
    DROP COLUMN reshape_claimed_until,
    DROP COLUMN reshape_failure,
    DROP COLUMN pending_shape,
    DROP COLUMN volume_gib,
    DROP COLUMN max_nodes,
    DROP COLUMN min_nodes,
    DROP COLUMN node_type;
