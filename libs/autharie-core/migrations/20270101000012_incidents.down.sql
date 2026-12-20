DELETE FROM fleet_audit_log WHERE target_incident_id IS NOT NULL;

ALTER TABLE fleet_audit_log
    DROP CONSTRAINT fleet_audit_log_names_one_target;

ALTER TABLE fleet_audit_log
    ADD CONSTRAINT fleet_audit_log_names_one_target
        CHECK (num_nonnulls(
            target_dataplane_id,
            target_subject,
            target_feature,
            target_announcement_id,
            target_location,
            target_offer_code
        ) = 1);

ALTER TABLE fleet_audit_log
    DROP COLUMN target_incident_id;

DROP TABLE incident_links;
DROP TABLE incident_timeline;
DROP TABLE incident_signals;
DROP TABLE incidents;
