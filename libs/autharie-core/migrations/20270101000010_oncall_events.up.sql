-- The feed a chat client follows. A reader asks for "everything after N", so
-- a sequence must never become visible after a higher one: an identity
-- column hands numbers out at insert time, not at commit time. The writer
-- therefore takes a transaction-scoped advisory lock before inserting, which
-- serialises appends until commit. Writes are rare (signals and incidents
-- changing state), so the cost is accepted.
CREATE TABLE oncall_events (
    id UUID PRIMARY KEY,
    sequence BIGINT GENERATED ALWAYS AS IDENTITY UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN (
        'signal.opened',
        'signal.closed',
        'incident.opened',
        'incident.taken',
        'incident.severity_changed',
        'incident.note_added',
        'incident.signal_attached',
        'incident.all_signals_closed',
        'incident.resolved',
        'oncall.page',
        'oncall.page_acknowledged',
        'oncall.shift_started',
        'oncall.swap_requested'
    )),
    data JSONB NOT NULL,
    at TIMESTAMPTZ NOT NULL
);

CREATE INDEX oncall_events_at_idx ON oncall_events (at);

CREATE TABLE oncall_event_cursors (
    consumer TEXT PRIMARY KEY,
    sequence BIGINT NOT NULL CHECK (sequence >= 0),
    updated_at TIMESTAMPTZ NOT NULL
);
