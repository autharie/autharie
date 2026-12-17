DELETE FROM fleet_audit_log WHERE target_location IS NOT NULL;

ALTER TABLE fleet_audit_log
    DROP CONSTRAINT fleet_audit_log_names_one_target;

ALTER TABLE fleet_audit_log
    ADD CONSTRAINT fleet_audit_log_names_one_target
        CHECK (num_nonnulls(
            target_dataplane_id,
            target_subject,
            target_feature,
            target_announcement_id
        ) = 1);

ALTER TABLE fleet_audit_log
    DROP COLUMN target_location;

DROP TABLE platform_locations;
