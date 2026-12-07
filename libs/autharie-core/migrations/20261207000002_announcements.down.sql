DELETE FROM fleet_audit_log WHERE target_announcement_id IS NOT NULL;

ALTER TABLE fleet_audit_log
    DROP CONSTRAINT fleet_audit_log_names_one_target;

ALTER TABLE fleet_audit_log
    ADD CONSTRAINT fleet_audit_log_names_one_target
        CHECK (num_nonnulls(target_dataplane_id, target_subject, target_feature) = 1);

ALTER TABLE fleet_audit_log
    DROP COLUMN target_announcement_id;

ALTER TABLE users
    DROP COLUMN announcements_seen_at;

DROP TABLE announcements;
