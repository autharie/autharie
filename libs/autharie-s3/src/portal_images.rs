use autharie_domain::{
    CoreError,
    portal_images::{PortalImageBytes, PortalImageKey, ports::PortalImageStore},
};

use crate::{ObjectStoreConfig, S3AnnouncementImageStore};

#[derive(Debug, Clone)]
pub struct S3PortalImageStore {
    store: S3AnnouncementImageStore,
}

impl S3PortalImageStore {
    pub fn new(config: ObjectStoreConfig) -> Self {
        Self {
            store: S3AnnouncementImageStore::new(config),
        }
    }
}

impl PortalImageStore for S3PortalImageStore {
    async fn put(&self, key: &PortalImageKey, image: &PortalImageBytes) -> Result<(), CoreError> {
        self.store
            .put_object(
                &key.object_key(),
                image.format().content_type(),
                image.as_slice(),
            )
            .await
    }

    async fn get(&self, key: &PortalImageKey) -> Result<Option<Vec<u8>>, CoreError> {
        self.store.get_object(&key.object_key()).await
    }

    async fn delete(&self, key: &PortalImageKey) -> Result<(), CoreError> {
        self.store.delete_object(&key.object_key()).await
    }
}
