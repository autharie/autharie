DELETE FROM cluster_inventory WHERE kind = 'security_group';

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

ALTER TABLE data_planes
    DROP CONSTRAINT data_planes_blueprint_known,
    ADD CONSTRAINT data_planes_blueprint_known CHECK (blueprint IN ('launch', 'starter'));

ALTER TABLE billing_tiers DROP CONSTRAINT billing_tiers_offer_known;

ALTER TABLE billing_tiers
    ADD CONSTRAINT billing_tiers_offer_known
    CHECK (offer IN ('free', 'launch', 'sandbox', 'standard', 'scale', 'starter', 'private'));
