-- Ten years. A longer window kept nothing more, since no archive is that old,
-- so shortening it here removes nothing.
UPDATE backup_schedules
SET keep_for_days = 3650
WHERE keep_for_days > 3650;

ALTER TABLE backup_schedules
    ADD CONSTRAINT backup_schedules_window_is_bounded
        CHECK (keep_for_days <= 3650);
