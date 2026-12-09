DROP FUNCTION announcement_reaches(announcements, UUID, TIMESTAMPTZ);

ALTER TABLE users
    ADD COLUMN announcements_seen_at TIMESTAMPTZ;

UPDATE users u
SET announcements_seen_at = latest.seen_at
FROM (
    SELECT user_id, max(seen_at) AS seen_at
    FROM announcement_reads
    GROUP BY user_id
) latest
WHERE latest.user_id = u.id;

DROP TABLE announcement_reads;
DROP TABLE announcement_organisations;

DROP INDEX idx_announcements_published;

ALTER TABLE announcements
    ADD COLUMN body   TEXT,
    ADD COLUMN link   TEXT,
    ADD COLUMN status TEXT NOT NULL DEFAULT 'draft';

UPDATE announcements a
SET body = (
        SELECT string_agg((point ->> 'title') || E'\n' || (point ->> 'text'), E'\n\n' ORDER BY position)
        FROM jsonb_array_elements(a.points) WITH ORDINALITY AS listed(point, position)
    ),
    link = CASE
        WHEN a.action -> 'target' ->> 'kind' = 'url' THEN a.action -> 'target' ->> 'url'
    END,
    status = CASE WHEN a.published_at IS NULL THEN 'draft' ELSE 'published' END;

ALTER TABLE announcements
    DROP CONSTRAINT announcements_category_is_known,
    DROP CONSTRAINT announcements_audience_is_known,
    DROP CONSTRAINT announcements_holds_one_to_six_points,
    DROP CONSTRAINT announcements_expires_after_publication,
    DROP COLUMN category,
    DROP COLUMN important,
    DROP COLUMN points,
    DROP COLUMN action,
    DROP COLUMN audience,
    DROP COLUMN expires_at,
    ALTER COLUMN body SET NOT NULL,
    ADD CONSTRAINT announcements_status_is_known
        CHECK (status IN ('draft', 'published')),
    ADD CONSTRAINT announcements_published_has_a_date
        CHECK ((status = 'published') = (published_at IS NOT NULL)),
    ADD CONSTRAINT announcements_body_length
        CHECK (char_length(body) BETWEEN 1 AND 2000),
    ADD CONSTRAINT announcements_link_length
        CHECK (link IS NULL OR char_length(link) BETWEEN 1 AND 500);

CREATE INDEX idx_announcements_published
    ON announcements (published_at DESC, id DESC)
    WHERE status = 'published';
