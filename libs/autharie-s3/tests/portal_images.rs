//! The portal image store against a real object store.
//!
//! **Runs only when `OBJECT_STORE_ENDPOINT` is set**, like `announcement_images.rs`.
//!
//! ```sh
//! OBJECT_STORE_ENDPOINT=http://localhost:9800 \
//!   cargo test -p autharie-s3 --test portal_images
//! ```

use autharie_domain::{
    backups::BucketName,
    portal_images::{PortalImageBytes, PortalImageKey, ports::PortalImageStore},
};
use autharie_s3::{
    ObjectStoreConfig, S3AnnouncementImageStore, S3PortalImageStore, StoreEncryption,
};
use uuid::Uuid;

fn config() -> Option<ObjectStoreConfig> {
    let endpoint = std::env::var("OBJECT_STORE_ENDPOINT")
        .ok()
        .filter(|value| !value.is_empty());

    let Some(endpoint) = endpoint else {
        assert!(
            std::env::var("REQUIRE_OBJECT_STORE_ENDPOINT").is_err(),
            "REQUIRE_OBJECT_STORE_ENDPOINT is set but OBJECT_STORE_ENDPOINT is not: these tests would have skipped and reported success"
        );
        eprintln!("skipping: OBJECT_STORE_ENDPOINT is not set, see this file's documentation");
        return None;
    };

    Some(ObjectStoreConfig {
        endpoint: Some(endpoint),
        region: "us-east-1".to_string(),
        access_key_id: std::env::var("OBJECT_STORE_ACCESS_KEY")
            .unwrap_or_else(|_| "autharie".to_string()),
        secret_access_key: std::env::var("OBJECT_STORE_SECRET_KEY")
            .unwrap_or_else(|_| "autharieautharie".to_string()),
        force_path_style: true,
        bucket: BucketName::new(format!("autharie-test-{}", Uuid::new_v4().simple())).unwrap(),
        encryption: StoreEncryption::Managed,
    })
}

fn png() -> PortalImageBytes {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&[7; 1024]);

    PortalImageBytes::try_from(bytes).unwrap()
}

#[tokio::test]
async fn an_image_is_read_back_byte_for_byte_and_gone_once_deleted() {
    let Some(config) = config() else {
        return;
    };
    S3AnnouncementImageStore::new(config.clone())
        .ensure_bucket()
        .await
        .expect("a bucket");
    let store = S3PortalImageStore::new(config);
    let key = PortalImageKey::generate();
    let image = png();

    store.put(&key, &image).await.expect("written");
    let read = store.get(&key).await.expect("read");
    store.delete(&key).await.expect("deleted");
    let after = store.get(&key).await.expect("read again");

    assert_eq!(read.as_deref(), Some(image.as_slice()));
    assert_eq!(after, None);
}

#[tokio::test]
async fn an_svg_is_read_back_byte_for_byte() {
    let Some(config) = config() else {
        return;
    };
    S3AnnouncementImageStore::new(config.clone())
        .ensure_bucket()
        .await
        .expect("a bucket");
    let store = S3PortalImageStore::new(config);
    let key = PortalImageKey::generate();
    let image = PortalImageBytes::try_from(
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>"
            .to_vec(),
    )
    .unwrap();

    store.put(&key, &image).await.expect("written");
    let read = store.get(&key).await.expect("read");
    store.delete(&key).await.expect("deleted");

    assert_eq!(read.as_deref(), Some(image.as_slice()));
}
