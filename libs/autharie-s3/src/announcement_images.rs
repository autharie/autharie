use autharie_domain::{
    CoreError,
    announcements::{ImageBytes, ImageKey, ports::AnnouncementImageStore},
    backups::ObjectStoreError,
};
use aws_sdk_s3::{error::SdkError, primitives::ByteStream};

use crate::{ObjectStoreConfig, S3ObjectStore, classify, encrypt};

/// Announcement images, one object per key, in the bucket the configuration
/// names. Same store, credentials and encryption as the archives; never the
/// same bucket.
#[derive(Debug, Clone)]
pub struct S3AnnouncementImageStore {
    store: S3ObjectStore,
}

impl S3AnnouncementImageStore {
    pub fn new(config: ObjectStoreConfig) -> Self {
        Self {
            store: S3ObjectStore::new(config),
        }
    }

    pub async fn ensure_bucket(&self) -> Result<(), ObjectStoreError> {
        self.store
            .create_bucket_if_absent(self.store.bucket())
            .await
    }
}

impl AnnouncementImageStore for S3AnnouncementImageStore {
    async fn put(&self, key: &ImageKey, image: &ImageBytes) -> Result<(), CoreError> {
        let request = self
            .store
            .client()
            .put_object()
            .bucket(self.store.bucket().as_str())
            .key(key.as_str())
            .content_type(image.format().content_type())
            .body(ByteStream::from(image.as_slice().to_vec()));

        encrypt(self.store.encryption(), request)
            .send()
            .await
            .map_err(|error| classify("put", key.as_str(), error))?;

        Ok(())
    }

    async fn get(&self, key: &ImageKey) -> Result<Option<Vec<u8>>, CoreError> {
        let response = self
            .store
            .client()
            .get_object()
            .bucket(self.store.bucket().as_str())
            .key(key.as_str())
            .send()
            .await;

        let output = match response {
            Ok(output) => output,
            Err(SdkError::ServiceError(inner)) if inner.err().is_no_such_key() => return Ok(None),
            Err(error) => return Err(classify("get", key.as_str(), error).into()),
        };

        let bytes = output
            .body
            .collect()
            .await
            .map_err(|error| ObjectStoreError::Unavailable {
                operation: "get".to_string(),
                location: key.to_string(),
                reason: error.to_string(),
            })?;

        Ok(Some(bytes.to_vec()))
    }

    async fn delete(&self, key: &ImageKey) -> Result<(), CoreError> {
        self.store
            .client()
            .delete_object()
            .bucket(self.store.bucket().as_str())
            .key(key.as_str())
            .send()
            .await
            .map_err(|error| classify("delete", key.as_str(), error))?;

        Ok(())
    }
}
