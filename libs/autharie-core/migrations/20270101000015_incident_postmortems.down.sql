DROP INDEX idx_incidents_postmortem_due;

ALTER TABLE incidents
    DROP CONSTRAINT incidents_postmortem_url_length,
    DROP CONSTRAINT incidents_postmortem_url_needs_publication,
    DROP CONSTRAINT incidents_postmortem_is_of_a_resolved_incident;

ALTER TABLE incidents
    DROP COLUMN postmortem_url,
    DROP COLUMN postmortem_published_at;
