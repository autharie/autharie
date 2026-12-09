ALTER TABLE announcements
    ADD COLUMN category   TEXT    NOT NULL DEFAULT 'new',
    ADD COLUMN important  BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN points     JSONB,
    ADD COLUMN action     JSONB,
    ADD COLUMN audience   TEXT    NOT NULL DEFAULT 'everyone',
    ADD COLUMN expires_at TIMESTAMPTZ;

UPDATE announcements
SET points = jsonb_build_array(jsonb_build_object(
        'icon', 'sparkles',
        'title', btrim(left(title, 60)),
        'text', btrim(left(body, 240))
    )),
    action = CASE
        WHEN link IS NULL THEN NULL
        ELSE jsonb_build_object(
            'label', 'Learn more',
            'target', jsonb_build_object('kind', 'url', 'url', link)
        )
    END;

DROP INDEX idx_announcements_published;

ALTER TABLE announcements
    DROP CONSTRAINT announcements_status_is_known,
    DROP CONSTRAINT announcements_published_has_a_date,
    DROP CONSTRAINT announcements_body_length,
    DROP CONSTRAINT announcements_link_length,
    DROP COLUMN body,
    DROP COLUMN link,
    DROP COLUMN status,
    ALTER COLUMN points SET NOT NULL,
    ALTER COLUMN category DROP DEFAULT,
    ALTER COLUMN audience DROP DEFAULT,
    ADD CONSTRAINT announcements_category_is_known
        CHECK (category IN ('new', 'improvement', 'fix', 'maintenance')),
    ADD CONSTRAINT announcements_audience_is_known
        CHECK (audience IN ('everyone', 'organisations')),
    ADD CONSTRAINT announcements_holds_one_to_six_points
        CHECK (jsonb_typeof(points) = 'array' AND jsonb_array_length(points) BETWEEN 1 AND 6),
    ADD CONSTRAINT announcements_expires_after_publication
        CHECK (expires_at IS NULL OR published_at IS NULL OR expires_at > published_at);

CREATE INDEX idx_announcements_published
    ON announcements (published_at DESC, id DESC)
    WHERE published_at IS NOT NULL;

CREATE TABLE announcement_organisations (
    announcement_id UUID NOT NULL REFERENCES announcements(id) ON DELETE CASCADE,
    organisation_id UUID NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,

    PRIMARY KEY (announcement_id, organisation_id)
);

CREATE INDEX idx_announcement_organisations_organisation
    ON announcement_organisations (organisation_id);

CREATE TABLE announcement_reads (
    announcement_id UUID        NOT NULL REFERENCES announcements(id) ON DELETE CASCADE,
    user_id         UUID        NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    seen_at         TIMESTAMPTZ NOT NULL,
    clicked_at      TIMESTAMPTZ,

    PRIMARY KEY (announcement_id, user_id)
);

CREATE INDEX idx_announcement_reads_user
    ON announcement_reads (user_id);

INSERT INTO announcement_reads (announcement_id, user_id, seen_at)
SELECT a.id, u.id, u.announcements_seen_at
FROM users u
JOIN announcements a
  ON a.published_at IS NOT NULL
 AND a.published_at <= u.announcements_seen_at
WHERE u.announcements_seen_at IS NOT NULL;

ALTER TABLE users
    DROP COLUMN announcements_seen_at;

CREATE FUNCTION announcement_reaches(announcement announcements, reader UUID, at TIMESTAMPTZ)
RETURNS BOOLEAN
LANGUAGE sql
STABLE
AS $$
    SELECT announcement.published_at IS NOT NULL
       AND announcement.published_at <= at
       AND (announcement.expires_at IS NULL OR announcement.expires_at > at)
       AND (
            announcement.audience = 'everyone'
            OR EXISTS (
                SELECT 1
                FROM announcement_organisations target
                JOIN organisations organisation ON organisation.id = target.organisation_id
                JOIN members member ON member.organisation_id = target.organisation_id
                WHERE target.announcement_id = announcement.id
                  AND organisation.deleted_at IS NULL
                  AND member.user_id = reader
            )
       )
$$;
