CREATE SEQUENCE support_ticket_seq;

CREATE TABLE support_tickets (
    id              UUID        PRIMARY KEY,
    reference       TEXT        NOT NULL UNIQUE,
    organisation_id UUID        NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    requester_id    UUID        NOT NULL,
    requester_name  TEXT        NOT NULL,
    scope           TEXT        NOT NULL CHECK (scope IN ('organisation', 'deployment')),
    deployment_id   UUID        NULL,
    category        TEXT        NOT NULL CHECK (char_length(category) BETWEEN 1 AND 60),
    severity        TEXT        NOT NULL CHECK (severity IN ('blocked', 'degraded', 'question')),
    subject         TEXT        NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 200),
    status          TEXT        NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'wait', 'done')),
    application     TEXT        NULL CHECK (application IS NULL OR char_length(application) BETWEEN 1 AND 100),
    context         JSONB       NOT NULL DEFAULT '{}',
    hints           JSONB       NOT NULL DEFAULT '[]',
    created_at      TIMESTAMPTZ NOT NULL,
    updated_at      TIMESTAMPTZ NOT NULL,
    CHECK ((scope = 'deployment') = (deployment_id IS NOT NULL))
);

CREATE INDEX idx_support_tickets_organisation
    ON support_tickets (organisation_id, updated_at DESC, id DESC);

CREATE TABLE support_messages (
    id          UUID        PRIMARY KEY,
    ticket_id   UUID        NOT NULL REFERENCES support_tickets(id) ON DELETE CASCADE,
    author_kind TEXT        NOT NULL CHECK (author_kind IN ('customer', 'support', 'agent', 'note')),
    author_name TEXT        NOT NULL,
    body        TEXT        NOT NULL CHECK (char_length(body) BETWEEN 1 AND 10000),
    triage      JSONB       NULL,
    created_at  TIMESTAMPTZ NOT NULL
);

CREATE INDEX idx_support_messages_ticket
    ON support_messages (ticket_id, created_at, id);

CREATE TABLE support_outbox (
    id              UUID        PRIMARY KEY,
    ticket_id       UUID        REFERENCES support_tickets(id) ON DELETE CASCADE,
    message_id      UUID        NULL,
    event           TEXT        NOT NULL CHECK (event IN ('ticket.created', 'message.created', 'ticket.status_changed')),
    payload         JSONB       NOT NULL,
    state           TEXT        NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'sent', 'failed')),
    attempts        INTEGER     NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL,
    last_error      TEXT        NULL,
    created_at      TIMESTAMPTZ NOT NULL,
    sent_at         TIMESTAMPTZ NULL
);

CREATE INDEX idx_support_outbox_pending
    ON support_outbox (next_attempt_at) WHERE state = 'pending';

CREATE INDEX idx_support_outbox_ticket
    ON support_outbox (ticket_id, created_at);
