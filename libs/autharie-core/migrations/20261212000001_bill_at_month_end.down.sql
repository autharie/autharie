ALTER TABLE billing_accounts
    ADD COLUMN provider_subscription_id TEXT NULL;

ALTER TABLE billing_subscriptions
    ADD COLUMN provider_subscription_id TEXT NULL,
    ADD COLUMN provider_item_id TEXT NULL,
    ADD CONSTRAINT billing_subscriptions_item_has_subscription
        CHECK ((provider_item_id IS NULL) = (provider_subscription_id IS NULL));

ALTER TABLE billing_statements
    ADD COLUMN source TEXT NOT NULL DEFAULT 'rated'
        CONSTRAINT billing_statements_source_known CHECK (source IN ('rated', 'provider')),
    ADD CONSTRAINT billing_statements_provider_has_invoice
        CHECK (source = 'rated' OR provider_invoice_id IS NOT NULL),
    DROP CONSTRAINT billing_statements_one_per_period,
    ADD CONSTRAINT billing_statements_one_per_period_and_source
        UNIQUE (organisation_id, period, source);
