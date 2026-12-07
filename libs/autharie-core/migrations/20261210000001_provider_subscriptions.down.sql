ALTER TABLE billing_subscriptions
    DROP CONSTRAINT billing_subscriptions_item_has_subscription,
    DROP COLUMN provider_item_id,
    DROP COLUMN provider_subscription_id;

ALTER TABLE billing_accounts
    DROP COLUMN provider_subscription_id;
