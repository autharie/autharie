-- Catalogue offers were created, repriced and deleted without leaving a trace.
-- An offer is named by its code, which is text and not a UUID, so it gets its
-- own column like a feature key does, and the one-target rule counts it.
ALTER TABLE fleet_audit_log
    ADD COLUMN target_offer_code TEXT;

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
