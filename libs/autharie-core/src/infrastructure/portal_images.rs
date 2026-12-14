use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use autharie_domain::{
    CoreError,
    portal_images::{PortalImageBytes, PortalImageError, PortalImageKey, ports::PortalImageStore},
};
use autharie_s3::S3PortalImageStore;

#[derive(Debug, Clone, Default)]
pub struct MemoryPortalImages(Arc<Mutex<HashMap<PortalImageKey, Vec<u8>>>>);

impl MemoryPortalImages {
    pub fn keys(&self) -> Vec<PortalImageKey> {
        self.objects().keys().cloned().collect()
    }

    fn objects(&self) -> std::sync::MutexGuard<'_, HashMap<PortalImageKey, Vec<u8>>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Debug, Clone, Default)]
pub enum PortalImages {
    #[default]
    Unconfigured,
    Memory(MemoryPortalImages),
    S3(S3PortalImageStore),
}

impl PortalImageStore for PortalImages {
    async fn put(&self, key: &PortalImageKey, image: &PortalImageBytes) -> Result<(), CoreError> {
        match self {
            Self::Unconfigured => Err(PortalImageError::Unavailable.into()),
            Self::Memory(memory) => {
                memory
                    .objects()
                    .insert(key.clone(), image.as_slice().to_vec());
                Ok(())
            }
            Self::S3(store) => store.put(key, image).await,
        }
    }

    async fn get(&self, key: &PortalImageKey) -> Result<Option<Vec<u8>>, CoreError> {
        match self {
            Self::Unconfigured => Err(PortalImageError::Unavailable.into()),
            Self::Memory(memory) => Ok(memory.objects().get(key).cloned()),
            Self::S3(store) => store.get(key).await,
        }
    }

    async fn delete(&self, key: &PortalImageKey) -> Result<(), CoreError> {
        match self {
            Self::Unconfigured => Err(PortalImageError::Unavailable.into()),
            Self::Memory(memory) => {
                memory.objects().remove(key);
                Ok(())
            }
            Self::S3(store) => store.delete(key).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> PortalImageBytes {
        PortalImageBytes::try_from(vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]).unwrap()
    }

    #[tokio::test]
    async fn an_installation_without_a_bucket_stores_no_image() {
        let images = PortalImages::default();
        let key = PortalImageKey::generate();
        let unavailable = |result: Result<(), CoreError>| {
            matches!(
                result,
                Err(CoreError::PortalImage(PortalImageError::Unavailable))
            )
        };

        assert!(unavailable(images.put(&key, &png()).await));
        assert!(unavailable(images.get(&key).await.map(drop)));
        assert!(unavailable(images.delete(&key).await));
    }

    #[tokio::test]
    async fn images_kept_in_memory_are_read_back_and_deleted() {
        let memory = MemoryPortalImages::default();
        let images = PortalImages::Memory(memory.clone());
        let key = PortalImageKey::generate();

        images.put(&key, &png()).await.unwrap();
        let read = images.get(&key).await.unwrap();
        let held = memory.keys();
        images.delete(&key).await.unwrap();

        assert_eq!(read.as_deref(), Some(png().as_slice()));
        assert_eq!(held, vec![key.clone()]);
        assert_eq!(images.get(&key).await.unwrap(), None);
    }
}
