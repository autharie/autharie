-- The claim now also takes a plane whose build was interrupted after its Herald
-- was bound, so the index no longer filters on the binding.
DROP INDEX idx_data_planes_customer_to_provision;

CREATE INDEX idx_data_planes_customer_to_provision
    ON data_planes (created_at)
    WHERE mode = 'customer' AND status = 'provisioning';
