CREATE FUNCTION data_plane_organisations_release_organisation() RETURNS trigger AS $$
BEGIN
    DELETE FROM data_plane_organisations WHERE organisation_id = NEW.id;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER data_plane_organisations_release_on_soft_delete
    AFTER UPDATE OF deleted_at ON organisations
    FOR EACH ROW
    WHEN (NEW.deleted_at IS NOT NULL AND OLD.deleted_at IS NULL)
    EXECUTE FUNCTION data_plane_organisations_release_organisation();

DELETE FROM data_plane_organisations
WHERE organisation_id IN (SELECT id FROM organisations WHERE deleted_at IS NOT NULL);
