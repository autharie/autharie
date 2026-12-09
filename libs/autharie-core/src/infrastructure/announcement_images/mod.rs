use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use autharie_domain::{
    CoreError,
    announcements::{AnnouncementError, ImageBytes, ImageKey, ports::AnnouncementImageStore},
};
use autharie_s3::S3AnnouncementImageStore;

/// Images kept in this process, for tests that go through the whole service
/// without an object store.
#[derive(Debug, Clone, Default)]
pub struct MemoryAnnouncementImages(Arc<Mutex<HashMap<ImageKey, Vec<u8>>>>);

impl MemoryAnnouncementImages {
    pub fn keys(&self) -> Vec<ImageKey> {
        self.objects().keys().cloned().collect()
    }

    fn objects(&self) -> std::sync::MutexGuard<'_, HashMap<ImageKey, Vec<u8>>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Debug, Clone, Default)]
pub enum AnnouncementImages {
    #[default]
    Unconfigured,
    Memory(MemoryAnnouncementImages),
    S3(S3AnnouncementImageStore),
}

impl AnnouncementImageStore for AnnouncementImages {
    async fn put(&self, key: &ImageKey, image: &ImageBytes) -> Result<(), CoreError> {
        match self {
            Self::Unconfigured => Err(AnnouncementError::ImagesUnavailable.into()),
            Self::Memory(memory) => {
                memory
                    .objects()
                    .insert(key.clone(), image.as_slice().to_vec());
                Ok(())
            }
            Self::S3(store) => store.put(key, image).await,
        }
    }

    async fn get(&self, key: &ImageKey) -> Result<Option<Vec<u8>>, CoreError> {
        match self {
            Self::Unconfigured => Err(AnnouncementError::ImagesUnavailable.into()),
            Self::Memory(memory) => Ok(memory.objects().get(key).cloned()),
            Self::S3(store) => store.get(key).await,
        }
    }

    async fn delete(&self, key: &ImageKey) -> Result<(), CoreError> {
        match self {
            Self::Unconfigured => Err(AnnouncementError::ImagesUnavailable.into()),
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

    fn png() -> ImageBytes {
        ImageBytes::try_from(vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]).unwrap()
    }

    #[tokio::test]
    async fn an_installation_without_a_bucket_stores_no_image() {
        let images = AnnouncementImages::default();
        let key = ImageKey::generate();
        let unavailable = |result: Result<(), CoreError>| {
            matches!(
                result,
                Err(CoreError::Announcement(
                    AnnouncementError::ImagesUnavailable
                ))
            )
        };

        assert!(unavailable(images.put(&key, &png()).await));
        assert!(unavailable(images.get(&key).await.map(drop)));
        assert!(unavailable(images.delete(&key).await));
    }

    #[tokio::test]
    async fn images_kept_in_memory_are_read_back_and_deleted() {
        let memory = MemoryAnnouncementImages::default();
        let images = AnnouncementImages::Memory(memory.clone());
        let key = ImageKey::generate();

        images.put(&key, &png()).await.unwrap();
        let read = images.get(&key).await.unwrap();
        let held = memory.keys();
        images.delete(&key).await.unwrap();

        assert_eq!(read.as_deref(), Some(png().as_slice()));
        assert_eq!(held, vec![key.clone()]);
        assert_eq!(images.get(&key).await.unwrap(), None);
    }
}
