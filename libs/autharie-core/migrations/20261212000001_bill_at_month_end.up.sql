-- Deployments are invoiced at the end of the month from Autharie's own rating,
-- not through provider subscriptions: the columns and the statement source
-- that 20261210000001 and 20261211000001 added are no longer used.
DELETE FROM billing_suspensions
WHERE statement_id IN (SELECT id FROM billing_statements WHERE source = 'provider');

DELETE FROM billing_statements WHERE source = 'provider';

ALTER TABLE billing_statements
    DROP CONSTRAINT billing_statements_one_per_period_and_source,
    DROP CONSTRAINT billing_statements_provider_has_invoice,
    DROP COLUMN source,
    ADD CONSTRAINT billing_statements_one_per_period UNIQUE (organisation_id, period);

ALTER TABLE billing_subscriptions
    DROP CONSTRAINT billing_subscriptions_item_has_subscription,
    DROP COLUMN provider_item_id,
    DROP COLUMN provider_subscription_id;

ALTER TABLE billing_accounts
    DROP COLUMN provider_subscription_id;
