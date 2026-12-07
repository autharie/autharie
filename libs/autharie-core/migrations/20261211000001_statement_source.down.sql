DELETE FROM billing_suspensions
WHERE statement_id IN (SELECT id FROM billing_statements WHERE source = 'provider');

DELETE FROM billing_statements WHERE source = 'provider';

ALTER TABLE billing_statements
    DROP CONSTRAINT billing_statements_one_per_period_and_source,
    DROP CONSTRAINT billing_statements_provider_has_invoice,
    DROP COLUMN source,
    ADD CONSTRAINT billing_statements_one_per_period UNIQUE (organisation_id, period);
