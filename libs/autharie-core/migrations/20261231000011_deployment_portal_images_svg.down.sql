DELETE FROM deployment_portal_images WHERE content_type = 'image/svg+xml';

ALTER TABLE deployment_portal_images
    DROP CONSTRAINT deployment_portal_images_content_type_is_known;

ALTER TABLE deployment_portal_images
    ADD CONSTRAINT deployment_portal_images_content_type_is_known
        CHECK (content_type IN ('image/png', 'image/jpeg', 'image/webp'));
