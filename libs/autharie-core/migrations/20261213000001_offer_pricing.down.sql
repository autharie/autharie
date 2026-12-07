ALTER TABLE billing_tiers
    DROP CONSTRAINT billing_tiers_unit_known,
    ADD CONSTRAINT billing_tiers_unit_known CHECK (unit = 'per_deployment_month'),
    DROP CONSTRAINT billing_tiers_entered_price_not_negative,
    DROP COLUMN entered_price_minor,
    DROP COLUMN vat_rate_bp,
    DROP COLUMN price_basis;
