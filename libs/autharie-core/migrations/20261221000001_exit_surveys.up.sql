CREATE TABLE exit_surveys (
    id              UUID        PRIMARY KEY,
    organisation_id UUID        NOT NULL REFERENCES organisations (id) ON DELETE CASCADE,
    deployment_id   UUID,
    reason          TEXT        NOT NULL,
    score           SMALLINT,
    comment         TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT exit_surveys_reason_is_known
        CHECK (reason IN (
            'project_finished',
            'too_expensive',
            'feature_missing',
            'technical_problems',
            'moving_away',
            'other'
        )),
    CONSTRAINT exit_surveys_score_range
        CHECK (score IS NULL OR score BETWEEN 1 AND 5),
    CONSTRAINT exit_surveys_comment_length
        CHECK (comment IS NULL OR char_length(comment) <= 1000)
);

CREATE INDEX idx_exit_surveys_created_at
    ON exit_surveys (created_at DESC, id DESC);
