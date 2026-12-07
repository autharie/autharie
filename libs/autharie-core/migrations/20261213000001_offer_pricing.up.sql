-- An offer states its monthly price on a tax basis (excluding or including tax), and the
-- unit of measure it is read in. `monthly_price_minor` stays what is charged, tax
-- included; `entered_price_minor` is what the operator typed, on `price_basis`.
ALTER TABLE billing_tiers
    ADD COLUMN price_basis TEXT NOT NULL DEFAULT 'including_tax'
        CONSTRAINT billing_tiers_price_basis_known
        CHECK (price_basis IN ('including_tax', 'excluding_tax')),
    ADD COLUMN vat_rate_bp INTEGER NOT NULL DEFAULT 0
        CONSTRAINT billing_tiers_vat_rate_not_negative CHECK (vat_rate_bp >= 0),
    ADD COLUMN entered_price_minor BIGINT;

-- Empty means "the monthly price": the rows written before this had no other.
UPDATE billing_tiers SET entered_price_minor = monthly_price_minor;

ALTER TABLE billing_tiers
    ADD CONSTRAINT billing_tiers_entered_price_not_negative CHECK (entered_price_minor >= 0),
    DROP CONSTRAINT billing_tiers_unit_known,
    ADD CONSTRAINT billing_tiers_unit_known CHECK (unit IN (
        'per_deployment_hour', 'per_deployment_day', 'per_deployment_week',
        'per_deployment_month'));
