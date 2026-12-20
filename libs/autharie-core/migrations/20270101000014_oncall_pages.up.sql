CREATE TABLE oncall_pages (
    id              UUID        PRIMARY KEY,
    incident_id     UUID        UNIQUE REFERENCES incidents (id) ON DELETE CASCADE,
    signal_id       UUID        UNIQUE REFERENCES signals (id) ON DELETE CASCADE,
    level           SMALLINT    NOT NULL,
    targets         TEXT[]      NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL,
    escalate_at     TIMESTAMPTZ,
    acknowledged_at TIMESTAMPTZ,
    acknowledged_by TEXT,

    CONSTRAINT oncall_pages_has_one_reason
        CHECK (num_nonnulls(incident_id, signal_id) = 1),
    CONSTRAINT oncall_pages_level_range
        CHECK (level BETWEEN 1 AND 3),
    CONSTRAINT oncall_pages_has_targets
        CHECK (cardinality(targets) BETWEEN 1 AND 2),
    CONSTRAINT oncall_pages_acknowledger_acknowledged
        CHECK (acknowledged_by IS NULL OR acknowledged_at IS NOT NULL),
    CONSTRAINT oncall_pages_acknowledged_stops_escalating
        CHECK (acknowledged_at IS NULL OR escalate_at IS NULL),
    CONSTRAINT oncall_pages_last_level_stops_escalating
        CHECK (level < 3 OR escalate_at IS NULL)
);

CREATE INDEX idx_oncall_pages_due
    ON oncall_pages (escalate_at)
    WHERE acknowledged_at IS NULL AND escalate_at IS NOT NULL;

CREATE INDEX idx_oncall_pages_open
    ON oncall_pages (created_at)
    WHERE acknowledged_at IS NULL;

CREATE TABLE oncall_handover (
    id                BOOLEAN     PRIMARY KEY DEFAULT TRUE CHECK (id),
    shift_starts_at   TIMESTAMPTZ NOT NULL,
    primary_subject   TEXT        NOT NULL,
    secondary_subject TEXT,
    shift_ends_at     TIMESTAMPTZ NOT NULL,
    announced_at      TIMESTAMPTZ NOT NULL
);
