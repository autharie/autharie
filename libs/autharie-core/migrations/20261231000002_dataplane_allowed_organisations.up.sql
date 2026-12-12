CREATE TABLE data_plane_organisations (
    data_plane_id   UUID NOT NULL REFERENCES data_planes(id) ON DELETE CASCADE,
    organisation_id UUID NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (data_plane_id, organisation_id)
);

CREATE INDEX data_plane_organisations_organisation
    ON data_plane_organisations (organisation_id);
