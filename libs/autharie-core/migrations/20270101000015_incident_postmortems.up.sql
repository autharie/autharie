ALTER TABLE incidents
    ADD COLUMN postmortem_published_at TIMESTAMPTZ,
    ADD COLUMN postmortem_url          TEXT;

ALTER TABLE incidents
    ADD CONSTRAINT incidents_postmortem_is_of_a_resolved_incident
        CHECK (postmortem_published_at IS NULL OR state = 'resolved'),
    ADD CONSTRAINT incidents_postmortem_url_needs_publication
        CHECK (postmortem_url IS NULL OR postmortem_published_at IS NOT NULL),
    ADD CONSTRAINT incidents_postmortem_url_length
        CHECK (postmortem_url IS NULL OR char_length(postmortem_url) BETWEEN 1 AND 2048);

CREATE INDEX idx_incidents_postmortem_due
    ON incidents (resolved_at DESC, id DESC)
    WHERE state = 'resolved' AND severity = 'sev1' AND postmortem_published_at IS NULL;
