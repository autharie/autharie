use autharie_domain::{
    CoreError,
    announcements::{ImageBytes, ImageKey, ports::AnnouncementImageStore},
    backups::ObjectStoreError,
};
use aws_sdk_s3::{error::SdkError, primitives::ByteStream};
use tracing::instrument;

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

    pub(crate) async fn put_object(
        &self,
        key: &str,
        content_type: &str,
        body: &[u8],
    ) -> Result<(), CoreError> {
        let request = self
            .store
            .client()
            .put_object()
            .bucket(self.store.bucket().as_str())
            .key(key)
            .content_type(content_type)
            .body(ByteStream::from(body.to_vec()));

        encrypt(self.store.encryption(), request)
            .send()
            .await
            .map_err(|error| classify("put", key, error))?;

        Ok(())
    }

    pub(crate) async fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, CoreError> {
        let response = self
            .store
            .client()
            .get_object()
            .bucket(self.store.bucket().as_str())
            .key(key)
            .send()
            .await;

        let output = match response {
            Ok(output) => output,
            Err(SdkError::ServiceError(inner)) if inner.err().is_no_such_key() => return Ok(None),
            Err(error) => return Err(classify("get", key, error).into()),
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

    pub(crate) async fn delete_object(&self, key: &str) -> Result<(), CoreError> {
        self.store
            .client()
            .delete_object()
            .bucket(self.store.bucket().as_str())
            .key(key)
            .send()
            .await
            .map_err(|error| classify("delete", key, error))?;

        Ok(())
    }
}

impl AnnouncementImageStore for S3AnnouncementImageStore {
    #[instrument(name = "s3.PutObject", skip_all, fields(otel.kind = "client", rpc.system = "aws-api", rpc.service = "S3", rpc.method = "PutObject"))]
    async fn put(&self, key: &ImageKey, image: &ImageBytes) -> Result<(), CoreError> {
        self.put_object(
            key.as_str(),
            image.format().content_type(),
            image.as_slice(),
        )
        .await
    }

    #[instrument(name = "s3.GetObject", skip_all, fields(otel.kind = "client", rpc.system = "aws-api", rpc.service = "S3", rpc.method = "GetObject"))]
    async fn get(&self, key: &ImageKey) -> Result<Option<Vec<u8>>, CoreError> {
        self.get_object(key.as_str()).await
    }

    #[instrument(name = "s3.DeleteObject", skip_all, fields(otel.kind = "client", rpc.system = "aws-api", rpc.service = "S3", rpc.method = "DeleteObject"))]
    async fn delete(&self, key: &ImageKey) -> Result<(), CoreError> {
        self.delete_object(key.as_str()).await
    }
}
