//! The announcement image store against a real object store.
//!
//! **Runs only when `OBJECT_STORE_ENDPOINT` is set**, like `object_store.rs`,
//! and for the same reason: absence of a key and bucket creation are answers
//! only an implementation gives.
//!
//! ```sh
//! OBJECT_STORE_ENDPOINT=http://localhost:9800 \
//!   cargo test -p autharie-s3 --test announcement_images
//! ```

use autharie_domain::{
    announcements::{ImageBytes, ImageKey, ports::AnnouncementImageStore},
    backups::BucketName,
};
use autharie_s3::{ObjectStoreConfig, S3AnnouncementImageStore, StoreEncryption};
use uuid::Uuid;

fn store() -> Option<S3AnnouncementImageStore> {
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

    Some(S3AnnouncementImageStore::new(ObjectStoreConfig {
        endpoint: Some(endpoint),
        region: "us-east-1".to_string(),
        access_key_id: std::env::var("OBJECT_STORE_ACCESS_KEY")
            .unwrap_or_else(|_| "autharie".to_string()),
        secret_access_key: std::env::var("OBJECT_STORE_SECRET_KEY")
            .unwrap_or_else(|_| "autharieautharie".to_string()),
        force_path_style: true,
        bucket: BucketName::new(format!("autharie-test-{}", Uuid::new_v4().simple())).unwrap(),
        encryption: StoreEncryption::Managed,
    }))
}

fn png() -> ImageBytes {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&[7; 1024]);

    ImageBytes::try_from(bytes).unwrap()
}

#[tokio::test]
async fn the_bucket_is_created_once_and_found_afterwards() {
    let Some(store) = store() else {
        return;
    };

    store.ensure_bucket().await.expect("created");
    store.ensure_bucket().await.expect("found");
}

#[tokio::test]
async fn an_image_is_read_back_byte_for_byte_and_gone_once_deleted() {
    let Some(store) = store() else {
        return;
    };
    store.ensure_bucket().await.expect("a bucket");
    let key = ImageKey::generate();
    let image = png();

    store.put(&key, &image).await.expect("written");
    let read = store.get(&key).await.expect("read");
    store.delete(&key).await.expect("deleted");
    let after = store.get(&key).await.expect("read again");

    assert_eq!(read.as_deref(), Some(image.as_slice()));
    assert_eq!(after, None);
}

#[tokio::test]
async fn a_key_nothing_was_written_under_reads_as_absent_and_deletes_quietly() {
    let Some(store) = store() else {
        return;
    };
    store.ensure_bucket().await.expect("a bucket");
    let key = ImageKey::generate();

    assert_eq!(store.get(&key).await.expect("read"), None);
    store.delete(&key).await.expect("nothing to delete");
}

#[tokio::test]
async fn a_store_that_is_not_there_is_an_error_and_not_an_absent_image() {
    let store = S3AnnouncementImageStore::new(ObjectStoreConfig {
        endpoint: Some("http://127.0.0.1:1".to_string()),
        region: "us-east-1".to_string(),
        access_key_id: "autharie".to_string(),
        secret_access_key: "autharieautharie".to_string(),
        force_path_style: true,
        bucket: BucketName::new("autharie-test-nowhere").unwrap(),
        encryption: StoreEncryption::None,
    });

    assert!(store.get(&ImageKey::generate()).await.is_err());
    assert!(store.put(&ImageKey::generate(), &png()).await.is_err());
}
