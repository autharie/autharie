-- The shared data planes an offer's deployments run on. An offer with no row here
-- runs on any shared data plane that has room, as every offer did before.
CREATE TABLE billing_tier_data_planes (
    tier_code TEXT NOT NULL REFERENCES billing_tiers (code) ON DELETE CASCADE,
    data_plane_id UUID NOT NULL REFERENCES data_planes (id) ON DELETE CASCADE,
    PRIMARY KEY (tier_code, data_plane_id)
);

CREATE INDEX billing_tier_data_planes_by_plane ON billing_tier_data_planes (data_plane_id);
