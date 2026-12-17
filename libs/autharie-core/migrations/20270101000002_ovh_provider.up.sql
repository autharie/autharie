ALTER TABLE data_planes
    DROP CONSTRAINT data_planes_provider_known,
    ADD CONSTRAINT data_planes_provider_known CHECK (provider IN ('scaleway', 'ovh'));

ALTER TABLE platform_locations
    DROP CONSTRAINT platform_locations_provider_known,
    ADD CONSTRAINT platform_locations_provider_known CHECK (provider IN ('scaleway', 'ovh'));

INSERT INTO platform_locations (provider, region, open)
VALUES ('ovh', 'GRA11', false),
       ('ovh', 'DE1', false),
       ('ovh', 'SBG5', false),
       ('ovh', 'UK1', false);
