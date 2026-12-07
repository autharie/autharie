CREATE TABLE announcements (
    id           UUID        PRIMARY KEY,
    title        TEXT        NOT NULL,
    body         TEXT        NOT NULL,
    link         TEXT,
    status       TEXT        NOT NULL DEFAULT 'draft',
    published_at TIMESTAMPTZ,
    created_at   TIMESTAMPTZ NOT NULL,
    updated_at   TIMESTAMPTZ NOT NULL,

    CONSTRAINT announcements_status_is_known
        CHECK (status IN ('draft', 'published')),
    CONSTRAINT announcements_published_has_a_date
        CHECK ((status = 'published') = (published_at IS NOT NULL)),
    CONSTRAINT announcements_title_length
        CHECK (char_length(title) BETWEEN 1 AND 120),
    CONSTRAINT announcements_body_length
        CHECK (char_length(body) BETWEEN 1 AND 2000),
    CONSTRAINT announcements_link_length
        CHECK (link IS NULL OR char_length(link) BETWEEN 1 AND 500)
);

CREATE INDEX idx_announcements_published
    ON announcements (published_at DESC, id DESC)
    WHERE status = 'published';

CREATE INDEX idx_announcements_created
    ON announcements (created_at DESC, id DESC);

ALTER TABLE users
    ADD COLUMN announcements_seen_at TIMESTAMPTZ;

ALTER TABLE fleet_audit_log
    ADD COLUMN target_announcement_id UUID;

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
