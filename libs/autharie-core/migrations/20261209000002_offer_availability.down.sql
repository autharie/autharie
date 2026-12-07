ALTER TABLE billing_tiers ADD COLUMN selectable BOOLEAN NOT NULL DEFAULT false;

UPDATE billing_tiers SET selectable = (availability = 'available');

ALTER TABLE billing_tiers DROP COLUMN availability;
