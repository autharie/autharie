CREATE TABLE incidents (
    id                    UUID        PRIMARY KEY,
    number                BIGINT      GENERATED ALWAYS AS IDENTITY UNIQUE,
    title                 TEXT        NOT NULL,
    description           TEXT,
    severity              TEXT        NOT NULL,
    state                 TEXT        NOT NULL,
    responsible           TEXT,

    subject_kind          TEXT,
    subject_dataplane_id  UUID,
    subject_deployment_id UUID,
    subject_action_id     UUID,

    opened_at             TIMESTAMPTZ NOT NULL,
    acknowledged_at       TIMESTAMPTZ,
    resolved_at           TIMESTAMPTZ,
    resolution            TEXT,

    follows               UUID        REFERENCES incidents (id),

    CONSTRAINT incidents_title_length
        CHECK (char_length(title) BETWEEN 1 AND 100),
    CONSTRAINT incidents_description_length
        CHECK (description IS NULL OR char_length(description) BETWEEN 1 AND 2000),
    CONSTRAINT incidents_resolution_length
        CHECK (resolution IS NULL OR char_length(resolution) BETWEEN 1 AND 2000),
    CONSTRAINT incidents_severity_is_known
        CHECK (severity IN ('sev1', 'sev2', 'sev3')),
    CONSTRAINT incidents_state_is_known
        CHECK (state IN ('open', 'acknowledged', 'resolved')),

    CONSTRAINT incidents_open_has_nothing_after
        CHECK (state <> 'open' OR (
            responsible IS NULL
            AND acknowledged_at IS NULL
            AND resolved_at IS NULL
            AND resolution IS NULL
        )),
    CONSTRAINT incidents_acknowledged_has_a_responsible
        CHECK (state <> 'acknowledged' OR (
            responsible IS NOT NULL
            AND acknowledged_at IS NOT NULL
            AND resolved_at IS NULL
            AND resolution IS NULL
        )),
    CONSTRAINT incidents_resolved_has_a_resolution
        CHECK (state <> 'resolved' OR (
            resolved_at IS NOT NULL
            AND resolution IS NOT NULL
        )),

    CONSTRAINT incidents_subject_is_whole
        CHECK (
            (subject_kind IS NULL
                AND num_nonnulls(subject_dataplane_id, subject_deployment_id, subject_action_id) = 0)
            OR (subject_kind = 'dataplane'
                AND subject_dataplane_id IS NOT NULL
                AND num_nonnulls(subject_deployment_id, subject_action_id) = 0)
            OR (subject_kind = 'deployment'
                AND subject_deployment_id IS NOT NULL
                AND num_nonnulls(subject_dataplane_id, subject_action_id) = 0)
            OR (subject_kind = 'action'
                AND subject_action_id IS NOT NULL
                AND num_nonnulls(subject_dataplane_id, subject_deployment_id) = 0)
        ),

    CONSTRAINT incidents_do_not_follow_themselves
        CHECK (follows IS NULL OR follows <> id)
);

CREATE INDEX idx_incidents_state_opened
    ON incidents (state, opened_at DESC, id DESC);

CREATE TABLE incident_signals (
    incident_id UUID        NOT NULL REFERENCES incidents (id) ON DELETE CASCADE,
    signal_id   UUID        NOT NULL,
    attached_at TIMESTAMPTZ NOT NULL,

    PRIMARY KEY (incident_id, signal_id)
);

CREATE INDEX idx_incident_signals_signal ON incident_signals (signal_id);

CREATE TABLE incident_timeline (
    id                UUID        PRIMARY KEY,
    incident_id       UUID        NOT NULL REFERENCES incidents (id) ON DELETE CASCADE,
    at                TIMESTAMPTZ NOT NULL,
    actor             TEXT,
    kind              TEXT        NOT NULL,
    text              TEXT        NOT NULL,
    source_author     TEXT,
    source_written_at TIMESTAMPTZ,

    CONSTRAINT incident_timeline_kind_is_known
        CHECK (kind IN (
            'opened',
            'taken',
            'severity_changed',
            'note',
            'signal_attached',
            'all_signals_closed',
            'resolved'
        )),
    CONSTRAINT incident_timeline_source_is_whole
        CHECK ((source_author IS NULL) = (source_written_at IS NULL)),
    CONSTRAINT incident_timeline_source_is_a_note
        CHECK (source_author IS NULL OR kind = 'note'),
    CONSTRAINT incident_timeline_source_author_length
        CHECK (source_author IS NULL OR char_length(source_author) BETWEEN 1 AND 100)
);

CREATE INDEX idx_incident_timeline_incident ON incident_timeline (incident_id, at, id);

CREATE TABLE incident_links (
    incident_id UUID        NOT NULL REFERENCES incidents (id) ON DELETE CASCADE,
    system      TEXT        NOT NULL CHECK (system IN ('discord')),
    refs        JSONB       NOT NULL,
    updated_at  TIMESTAMPTZ NOT NULL,

    PRIMARY KEY (incident_id, system)
);

ALTER TABLE fleet_audit_log
    ADD COLUMN target_incident_id UUID;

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
            target_offer_code,
            target_incident_id
        ) = 1);
