ALTER TABLE cluster_inventory
    DROP CONSTRAINT cluster_inventory_kind_known,
    ADD CONSTRAINT cluster_inventory_kind_known
        CHECK (kind IN ('cluster', 'node_pool', 'private_network'));

DROP INDEX idx_data_planes_to_provision;

CREATE INDEX idx_data_planes_customer_to_provision
    ON data_planes (created_at)
    WHERE mode = 'customer' AND status = 'provisioning';

ALTER TABLE data_planes
    DROP CONSTRAINT data_planes_owner_by_mode,
    DROP COLUMN egress_address,
    DROP COLUMN blueprint,
    ADD CONSTRAINT data_planes_owner_by_mode
        CHECK (
            (mode = 'dedicated'
                AND organisation_id IS NOT NULL
                AND deployment_id IS NULL
                AND credential_id IS NULL)
            OR (mode = 'customer'
                AND organisation_id IS NOT NULL
                AND deployment_id IS NOT NULL
                AND credential_id IS NOT NULL)
            OR (mode NOT IN ('dedicated', 'customer')
                AND organisation_id IS NULL
                AND deployment_id IS NULL
                AND credential_id IS NULL)
        );
