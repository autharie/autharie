-- One Discord message per signal transition: the open and the close.
--
-- Rows are written by the signal repository in the same statement as the
-- transition, so a signal cannot open or close without its event. A refresh of
-- an open signal writes nothing. Signals already open when this runs get no
-- event: the table starts empty on purpose.
CREATE TABLE signal_notifications (
    id              UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    signal_id       UUID        NOT NULL REFERENCES signals(id) ON DELETE CASCADE,
    transition      TEXT        NOT NULL CHECK (transition IN ('opened', 'closed')),
    state           TEXT        NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'sent', 'expired')),
    attempts        INTEGER     NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL,
    last_error      TEXT        NULL,
    created_at      TIMESTAMPTZ NOT NULL,
    sent_at         TIMESTAMPTZ NULL,

    CONSTRAINT signal_notifications_one_per_transition UNIQUE (signal_id, transition)
);

CREATE INDEX idx_signal_notifications_pending
    ON signal_notifications (next_attempt_at) WHERE state = 'pending';
