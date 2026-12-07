ALTER TABLE billing_tiers
    ADD COLUMN description TEXT,
    ADD COLUMN unit TEXT NOT NULL DEFAULT 'per_deployment_month'
        CONSTRAINT billing_tiers_unit_known CHECK (unit IN ('per_deployment_month')),
    ADD COLUMN limits JSONB NOT NULL DEFAULT '{}',
    ADD COLUMN legacy BOOLEAN NOT NULL DEFAULT true,
    ADD COLUMN provider_product_id TEXT,
    ADD COLUMN provider_price_id TEXT;
