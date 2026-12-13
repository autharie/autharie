ALTER TABLE data_planes
    ADD COLUMN provider TEXT NOT NULL DEFAULT 'scaleway'
        CONSTRAINT data_planes_provider_known CHECK (provider IN ('scaleway'));

CREATE INDEX idx_data_planes_shared_by_provider_region
    ON data_planes (provider, region)
    WHERE mode = 'shared' AND status = 'active';
