DROP INDEX idx_data_planes_shared_by_provider_region;

ALTER TABLE data_planes DROP COLUMN provider;
