ALTER TABLE backup_schedules
    ADD COLUMN last_drill_attempt_at TIMESTAMPTZ;
