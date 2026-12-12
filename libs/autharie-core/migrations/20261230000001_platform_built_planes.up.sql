ALTER TABLE data_planes
    ADD COLUMN blueprint TEXT NULL
        CONSTRAINT data_planes_blueprint_known CHECK (blueprint IN ('launch', 'starter')),
    ADD COLUMN egress_address TEXT NULL,
    DROP CONSTRAINT data_planes_owner_by_mode,
    ADD CONSTRAINT data_planes_owner_by_mode
        CHECK (
            (mode = 'dedicated'
                AND organisation_id IS NOT NULL
                AND deployment_id IS NULL
                AND credential_id IS NULL
                AND blueprint IS NULL)
            OR (mode = 'customer'
                AND organisation_id IS NOT NULL
                AND deployment_id IS NOT NULL
                AND credential_id IS NOT NULL
                AND blueprint IS NULL)
            OR (mode = 'exclusive'
                AND organisation_id IS NOT NULL
                AND deployment_id IS NOT NULL
                AND credential_id IS NULL
                AND blueprint IS NOT NULL
                AND blueprint <> 'launch')
            OR (mode NOT IN ('dedicated', 'customer', 'exclusive')
                AND organisation_id IS NULL
                AND deployment_id IS NULL
                AND credential_id IS NULL
                AND (blueprint IS NULL OR blueprint = 'launch'))
        );

DROP INDEX idx_data_planes_customer_to_provision;

CREATE INDEX idx_data_planes_to_provision
    ON data_planes (created_at)
    WHERE status = 'provisioning'
      AND (mode IN ('customer', 'exclusive') OR blueprint IS NOT NULL);

ALTER TABLE cluster_inventory
    DROP CONSTRAINT cluster_inventory_kind_known,
    ADD CONSTRAINT cluster_inventory_kind_known
        CHECK (kind IN (
            'cluster',
            'node_pool',
            'private_network',
            'public_gateway',
            'gateway_ip',
            'gateway_network'
        ));
