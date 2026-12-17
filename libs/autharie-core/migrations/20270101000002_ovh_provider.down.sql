DELETE FROM platform_locations WHERE provider = 'ovh';

ALTER TABLE platform_locations
    DROP CONSTRAINT platform_locations_provider_known,
    ADD CONSTRAINT platform_locations_provider_known CHECK (provider IN ('scaleway'));

ALTER TABLE data_planes
    DROP CONSTRAINT data_planes_provider_known,
    ADD CONSTRAINT data_planes_provider_known CHECK (provider IN ('scaleway'));
