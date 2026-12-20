CREATE TABLE oncall_rotation (
    id               BOOLEAN     PRIMARY KEY DEFAULT TRUE CHECK (id),
    members          TEXT[]      NOT NULL,
    shift_days       SMALLINT    NOT NULL,
    handover_weekday SMALLINT    NOT NULL,
    handover_time    TIME        NOT NULL,
    handover_zone    TEXT        NOT NULL,
    starts_on        DATE        NOT NULL,
    updated_at       TIMESTAMPTZ NOT NULL,

    CONSTRAINT oncall_rotation_has_members
        CHECK (cardinality(members) BETWEEN 1 AND 20),
    CONSTRAINT oncall_rotation_shift_days_range
        CHECK (shift_days BETWEEN 1 AND 28),
    CONSTRAINT oncall_rotation_weekday_is_iso
        CHECK (handover_weekday BETWEEN 1 AND 7)
);

CREATE TABLE oncall_overrides (
    id         UUID        PRIMARY KEY,
    role       TEXT        NOT NULL,
    subject    TEXT        NOT NULL,
    starts_at  TIMESTAMPTZ NOT NULL,
    ends_at    TIMESTAMPTZ NOT NULL,
    reason     TEXT,
    created_by TEXT        NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,

    CONSTRAINT oncall_overrides_role_is_known
        CHECK (role IN ('primary', 'secondary')),
    CONSTRAINT oncall_overrides_ends_after_start
        CHECK (ends_at > starts_at),
    CONSTRAINT oncall_overrides_at_most_eight_weeks
        CHECK (ends_at - starts_at <= INTERVAL '56 days'),
    CONSTRAINT oncall_overrides_reason_length
        CHECK (reason IS NULL OR char_length(reason) BETWEEN 1 AND 200)
);

CREATE INDEX idx_oncall_overrides_period ON oncall_overrides (ends_at, starts_at);

CREATE TABLE oncall_swaps (
    id              UUID        PRIMARY KEY,
    role            TEXT        NOT NULL,
    shift_starts_at TIMESTAMPTZ NOT NULL,
    requester       TEXT        NOT NULL,
    target          TEXT        NOT NULL,
    state           TEXT        NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL,
    decided_at      TIMESTAMPTZ,

    CONSTRAINT oncall_swaps_role_is_known
        CHECK (role IN ('primary', 'secondary')),
    CONSTRAINT oncall_swaps_state_is_known
        CHECK (state IN ('pending', 'accepted', 'refused', 'expired')),
    CONSTRAINT oncall_swaps_decided_iff_decision
        CHECK ((state IN ('accepted', 'refused')) = (decided_at IS NOT NULL)),
    CONSTRAINT oncall_swaps_not_with_oneself
        CHECK (requester <> target)
);

CREATE INDEX idx_oncall_swaps_state ON oncall_swaps (state, shift_starts_at);

ALTER TABLE fleet_audit_log
    ADD COLUMN target_oncall TEXT;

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
            target_incident_id,
            target_oncall
        ) = 1);
