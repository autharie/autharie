ALTER TABLE billing_accounts
    ADD COLUMN provider_subscription_id TEXT NULL;

ALTER TABLE billing_subscriptions
    ADD COLUMN provider_subscription_id TEXT NULL,
    ADD COLUMN provider_item_id TEXT NULL,
    ADD CONSTRAINT billing_subscriptions_item_has_subscription
        CHECK ((provider_item_id IS NULL) = (provider_subscription_id IS NULL));
