ALTER TABLE announcements
    ADD COLUMN image_key TEXT,
    ADD CONSTRAINT announcements_image_key_shape CHECK (image_key ~ '^[0-9a-f]{32}$');
