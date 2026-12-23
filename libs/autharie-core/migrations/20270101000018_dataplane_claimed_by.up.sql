-- The worker that made the last build or reshape claim. NULL when the claim
-- was made by a version that did not write it.
ALTER TABLE data_planes
    ADD COLUMN claimed_by UUID NULL;
