DROP INDEX idx_data_planes_customer_to_provision;

CREATE INDEX idx_data_planes_customer_to_provision
    ON data_planes (created_at)
    WHERE mode = 'customer' AND status = 'provisioning' AND herald_client_id IS NULL;
