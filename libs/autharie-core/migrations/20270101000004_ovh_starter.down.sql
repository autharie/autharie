DELETE FROM cluster_inventory WHERE kind = 'subnet';

ALTER TABLE cluster_inventory
    DROP CONSTRAINT cluster_inventory_kind_known,
    ADD CONSTRAINT cluster_inventory_kind_known
        CHECK (kind IN (
            'cluster',
            'node_pool',
            'private_network',
            'public_gateway',
            'gateway_ip',
            'gateway_network',
            'security_group'
        ));
