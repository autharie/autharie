-- Which operator a chat user is. One chat user per operator per chat system,
-- and the other way round, so a link is never ambiguous about who acts.
CREATE TABLE oncall_chat_links (
    system       TEXT        NOT NULL CHECK (system IN ('discord')),
    chat_user_id TEXT        NOT NULL,
    subject      TEXT        NOT NULL,
    linked_at    TIMESTAMPTZ NOT NULL,

    PRIMARY KEY (system, chat_user_id),
    CONSTRAINT oncall_chat_links_one_chat_user_per_subject UNIQUE (system, subject)
);

-- Only the hash of a code is kept: the code itself is shown once.
CREATE TABLE oncall_link_codes (
    code_hash    BYTEA       PRIMARY KEY,
    system       TEXT        NOT NULL CHECK (system IN ('discord')),
    chat_user_id TEXT        NOT NULL,
    expires_at   TIMESTAMPTZ NOT NULL,
    used_at      TIMESTAMPTZ NULL
);

CREATE INDEX idx_oncall_link_codes_expires_at ON oncall_link_codes (expires_at);
