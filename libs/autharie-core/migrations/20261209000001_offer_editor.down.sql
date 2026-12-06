ALTER TABLE billing_tiers
    DROP COLUMN provider_price_id,
    DROP COLUMN provider_product_id,
    DROP COLUMN legacy,
    DROP COLUMN limits,
    DROP COLUMN unit,
    DROP COLUMN description;
