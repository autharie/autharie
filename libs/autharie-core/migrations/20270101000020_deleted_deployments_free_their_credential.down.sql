-- NOT VALID: a deleted deployment may name a credential that is gone.
ALTER TABLE deployments
    ADD CONSTRAINT deployments_credential_id_fkey
        FOREIGN KEY (credential_id) REFERENCES cloud_credentials(id) ON DELETE RESTRICT NOT VALID,
    DROP COLUMN held_credential_id;
