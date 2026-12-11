ALTER TABLE billing_tiers DROP CONSTRAINT billing_tiers_offer_known;

ALTER TABLE billing_tiers
    ADD CONSTRAINT billing_tiers_offer_known
    CHECK (offer IN ('free', 'launch', 'sandbox', 'standard', 'scale', 'starter', 'private'));
