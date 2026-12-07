ALTER TABLE billing_statements
    ADD COLUMN source TEXT NOT NULL DEFAULT 'rated'
        CONSTRAINT billing_statements_source_known CHECK (source IN ('rated', 'provider')),
    ADD CONSTRAINT billing_statements_provider_has_invoice
        CHECK (source = 'rated' OR provider_invoice_id IS NOT NULL),
    DROP CONSTRAINT billing_statements_one_per_period,
    ADD CONSTRAINT billing_statements_one_per_period_and_source
        UNIQUE (organisation_id, period, source);
