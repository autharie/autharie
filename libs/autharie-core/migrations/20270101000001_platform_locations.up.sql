CREATE TABLE platform_locations (
    provider     TEXT        NOT NULL
        CONSTRAINT platform_locations_provider_known CHECK (provider IN ('scaleway')),
    region       TEXT        NOT NULL,
    open         BOOLEAN     NOT NULL DEFAULT true,
    max_clusters INTEGER
        CONSTRAINT platform_locations_max_clusters_positive CHECK (max_clusters >= 0),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, region)
);

INSERT INTO platform_locations (provider, region)
VALUES ('scaleway', 'fr-par'),
       ('scaleway', 'nl-ams'),
       ('scaleway', 'pl-waw'),
       ('scaleway', 'it-mil');

ALTER TABLE fleet_audit_log
    ADD COLUMN target_location TEXT;

ALTER TABLE fleet_audit_log
    DROP CONSTRAINT fleet_audit_log_names_one_target;

ALTER TABLE fleet_audit_log
    ADD CONSTRAINT fleet_audit_log_names_one_target
        CHECK (num_nonnulls(
            target_dataplane_id,
            target_subject,
            target_feature,
            target_announcement_id,
            target_location
        ) = 1);
