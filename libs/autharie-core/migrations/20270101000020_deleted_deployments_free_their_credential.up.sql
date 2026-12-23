-- A deployment that is deleted keeps its row for its retention, and the row
-- kept its cloud credential from being removed for as long. Only a deployment
-- that still needs the credential holds it now.
ALTER TABLE deployments
    ADD COLUMN held_credential_id UUID
        GENERATED ALWAYS AS (CASE WHEN status = 'deleted' THEN NULL ELSE credential_id END) STORED,
    ADD CONSTRAINT deployments_held_credential_id_fkey
        FOREIGN KEY (held_credential_id) REFERENCES cloud_credentials(id) ON DELETE RESTRICT,
    DROP CONSTRAINT deployments_credential_id_fkey;
