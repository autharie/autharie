ALTER TABLE billing_tiers
    ADD COLUMN availability TEXT NOT NULL DEFAULT 'hidden'
        CONSTRAINT billing_tiers_availability_known CHECK (availability IN ('available', 'hidden'));

UPDATE billing_tiers
SET availability = CASE WHEN selectable THEN 'available' ELSE 'hidden' END;

ALTER TABLE billing_tiers DROP COLUMN selectable;
