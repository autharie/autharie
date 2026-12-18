CREATE TABLE billing_cadences (
    organisation_id UUID NOT NULL,
    cadence TEXT NOT NULL
        CONSTRAINT billing_cadences_cadence_known CHECK (cadence IN ('monthly', 'hourly')),
    effective_from TEXT NOT NULL
        CONSTRAINT billing_cadences_period_shape CHECK (effective_from ~ '^[0-9]{4}-(0[1-9]|1[0-2])$'),
    set_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (organisation_id, effective_from)
);

INSERT INTO billing_cadences (organisation_id, cadence, effective_from, set_at)
SELECT id, 'hourly', '2000-01', now()
FROM organisations;

ALTER TABLE billing_subscriptions
    ADD COLUMN end_reason TEXT NULL
        CONSTRAINT billing_subscriptions_end_reason_known
        CHECK (end_reason IN ('deletion', 'tier_change', 'build_failure', 'suspension'));
