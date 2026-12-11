//! The S3 adapter against a real store rather than a mock.
//!
//! A mock of an object store asserts that a string was sent, which is the one
//! thing that was never in doubt. What is in doubt is whether path style
//! addressing, bucket creation, absence of a key and prefix listing behave the
//! way the port promises, and only an implementation can answer that.
//!
//! **Runs only when `OBJECT_STORE_ENDPOINT` is set**, and skips loudly
//! otherwise. There is no object store in CI yet, so making it mandatory would
//! turn every run red. With one:
//!
//! ```sh
//! OBJECT_STORE_ENDPOINT=http://localhost:9800 \
//!   cargo test -p autharie-s3 --test object_store
//! ```

use autharie_domain::{
    backups::{
        ArchivePrefix, BucketName,
        ports::{BackupStore, BackupStoreAdmin},
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
};
use autharie_s3::{ObjectStoreConfig, S3ObjectStore, StoreEncryption};
use uuid::Uuid;

/// A bucket per run, so a failed test never poisons the next one and the
/// suite can run against a store holding real buckets.
fn store() -> Option<(S3ObjectStore, BucketName)> {
    let endpoint = match std::env::var("OBJECT_STORE_ENDPOINT")
        .ok()
        .filter(|value| !value.is_empty())
    {
        Some(endpoint) => endpoint,
        None => {
            // Skipping is what lets a developer run `cargo test` without a
            // store. In CI that silence is the failure, and this is the same
            // guard the repository tests already carry for Postgres: five of
            // those went a whole chantier without running while reporting
            // success.
            assert!(
                std::env::var("REQUIRE_OBJECT_STORE_ENDPOINT").is_err(),
                "REQUIRE_OBJECT_STORE_ENDPOINT is set but OBJECT_STORE_ENDPOINT is not: these tests would have skipped and reported success"
            );
            return None;
        }
    };
    let bucket = BucketName::new(format!("autharie-test-{}", Uuid::new_v4().simple())).unwrap();

    let config = ObjectStoreConfig {
        endpoint: Some(endpoint),
        region: "us-east-1".to_string(),
        access_key_id: std::env::var("OBJECT_STORE_ACCESS_KEY")
            .unwrap_or_else(|_| "autharie".to_string()),
        secret_access_key: std::env::var("OBJECT_STORE_SECRET_KEY")
            .unwrap_or_else(|_| "autharieautharie".to_string()),
        force_path_style: true,
        bucket: bucket.clone(),
        encryption: StoreEncryption::Managed,
    };

    Some((S3ObjectStore::new(config), bucket))
}

macro_rules! store_or_skip {
    () => {
        match store() {
            Some(pair) => pair,
            None => {
                eprintln!(
                    "skipping: OBJECT_STORE_ENDPOINT is not set, see this file's documentation"
                );
                return;
            }
        }
    };
}

fn prefix() -> ArchivePrefix {
    ArchivePrefix::new(OrganisationId(Uuid::new_v4()), DeploymentId(Uuid::new_v4()))
}

#[tokio::test]
async fn an_object_written_comes_back_unchanged() {
    let (store, bucket) = store_or_skip!();
    store.ensure_bucket(&bucket).await.unwrap();

    let prefix = prefix();
    let at = prefix.object("manifest.json").unwrap();
    let body = br#"{"version":"26.0.0"}"#.to_vec();

    store
        .put(&at, body.clone(), "application/json")
        .await
        .unwrap();

    assert_eq!(store.get(&at).await.unwrap(), Some(body));
}

#[tokio::test]
async fn an_object_that_is_not_there_is_absent_rather_than_an_error() {
    let (store, bucket) = store_or_skip!();
    store.ensure_bucket(&bucket).await.unwrap();

    let at = prefix().object("never-written.json").unwrap();

    assert_eq!(store.get(&at).await.unwrap(), None);
}

#[tokio::test]
async fn a_listing_stops_at_the_prefix_it_was_given() {
    let (store, bucket) = store_or_skip!();
    store.ensure_bucket(&bucket).await.unwrap();

    let organisation = OrganisationId(Uuid::new_v4());
    let mine = ArchivePrefix::new(organisation, DeploymentId(Uuid::new_v4()));
    let theirs = ArchivePrefix::new(organisation, DeploymentId(Uuid::new_v4()));

    store
        .put(
            &mine.object("base/one").unwrap(),
            b"mine".to_vec(),
            "application/octet-stream",
        )
        .await
        .unwrap();
    store
        .put(
            &theirs.object("base/one").unwrap(),
            b"theirs".to_vec(),
            "application/octet-stream",
        )
        .await
        .unwrap();

    let listed = store.list(&mine).await.unwrap();

    assert_eq!(listed.len(), 1, "listing crossed into another deployment");
    assert_eq!(listed[0].key().as_str(), "base/one");
    assert_eq!(listed[0].prefix(), &mine);
}

#[tokio::test]
async fn a_deleted_object_is_gone() {
    let (store, bucket) = store_or_skip!();
    store.ensure_bucket(&bucket).await.unwrap();

    let at = prefix().object("transient").unwrap();
    store
        .put(&at, b"here".to_vec(), "application/octet-stream")
        .await
        .unwrap();

    store.delete(&at).await.unwrap();

    assert_eq!(store.get(&at).await.unwrap(), None);
}

#[tokio::test]
async fn ensuring_a_bucket_twice_is_not_an_error() {
    let (store, bucket) = store_or_skip!();

    store.ensure_bucket(&bucket).await.unwrap();
    store.ensure_bucket(&bucket).await.unwrap();
}

#[tokio::test]
async fn a_bucket_discards_the_parts_of_uploads_that_never_finished() {
    let (store, bucket) = store_or_skip!();
    store.ensure_bucket(&bucket).await.unwrap();

    let applied = store
        .client()
        .get_bucket_lifecycle_configuration()
        .bucket(bucket.as_str())
        .send()
        .await
        .expect("the store accepted the rule when the bucket was ensured, so it can be read back");

    let rule = applied
        .rules()
        .iter()
        .find(|rule| rule.id() == Some("abort-incomplete-multipart-uploads"))
        .expect("the rule every bucket this platform writes to must carry is missing");

    assert_eq!(
        rule.abort_incomplete_multipart_upload()
            .and_then(|abort| abort.days_after_initiation()),
        Some(autharie_domain::backups::INCOMPLETE_UPLOAD_GRACE_DAYS as i32)
    );
}

#[tokio::test]
async fn the_store_is_asked_to_encrypt_what_it_is_given() {
    let (store, bucket) = store_or_skip!();
    store.ensure_bucket(&bucket).await.unwrap();

    let at = prefix().object("encrypted.json").unwrap();
    store
        .put(&at, b"{}".to_vec(), "application/json")
        .await
        .unwrap();

    let head = store
        .client()
        .head_object()
        .bucket(bucket.as_str())
        .key(at.as_path())
        .send()
        .await
        .unwrap();

    // Worth asserting because the failure mode is silent: a store that ignores
    // the header returns a perfectly good object, and the bucket holds
    // plaintext nobody asked it to hold.
    assert!(
        head.server_side_encryption().is_some(),
        "the store accepted the object and did not encrypt it"
    );
}

#[test]
fn store_encryption_is_read_from_configuration() {
    assert_eq!(
        StoreEncryption::parse("managed"),
        Ok(StoreEncryption::Managed)
    );
    assert_eq!(StoreEncryption::parse(""), Ok(StoreEncryption::Managed));
    assert_eq!(StoreEncryption::parse("none"), Ok(StoreEncryption::None));
    assert_eq!(
        StoreEncryption::parse("kms:abc-123"),
        Ok(StoreEncryption::ProviderKey {
            key_id: "abc-123".to_string()
        })
    );

    // A mode nobody can satisfy is refused rather than falling back to the
    // default: an installation that asked for a KMS key and silently got the
    // store's own would believe something untrue about its own bucket.
    assert!(StoreEncryption::parse("kms:").is_err());
    assert!(StoreEncryption::parse("sometimes").is_err());
}

async fn put_dump(store: &S3ObjectStore, bucket: &BucketName, key: &str, body: &[u8]) {
    store
        .client()
        .put_object()
        .bucket(bucket.as_str())
        .key(key)
        .body(body.to_vec().into())
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn dumps_are_listed_newest_first_with_their_sizes_and_only_for_their_deployment() {
    use autharie_domain::backups::dumps::DumpStore;

    let (store, bucket) = store_or_skip!();
    store.ensure_bucket(&bucket).await.unwrap();

    let mine = DeploymentId(Uuid::new_v4());
    let theirs = DeploymentId(Uuid::new_v4());

    put_dump(
        &store,
        &bucket,
        &format!("dumps/{}/20261019T023000Z.dump", mine.0),
        b"12345",
    )
    .await;
    put_dump(
        &store,
        &bucket,
        &format!("dumps/{}/20261021T023000Z.dump", mine.0),
        b"1234567",
    )
    .await;
    put_dump(
        &store,
        &bucket,
        &format!("dumps/{}/20261020T023000Z.dump", mine.0),
        b"123",
    )
    .await;
    put_dump(
        &store,
        &bucket,
        &format!("dumps/{}/20261022T023000Z.sql", mine.0),
        b"nope",
    )
    .await;
    put_dump(
        &store,
        &bucket,
        &format!("dumps/{}/latest.dump", mine.0),
        b"nope",
    )
    .await;
    put_dump(
        &store,
        &bucket,
        &format!("dumps/{}/20261023T023000Z.dump", theirs.0),
        b"theirs",
    )
    .await;

    let listed = store.list_dumps(&mine).await.unwrap();

    let seen: Vec<(String, u64)> = listed
        .iter()
        .map(|dump| (dump.name.to_string(), dump.size_bytes))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("20261021T023000Z".to_string(), 7),
            ("20261020T023000Z".to_string(), 3),
            ("20261019T023000Z".to_string(), 5),
        ]
    );
    assert_eq!(listed[0].taken_at, listed[0].name.taken_at());
}

#[tokio::test]
async fn a_deployment_with_no_dumps_lists_none() {
    use autharie_domain::backups::dumps::DumpStore;

    let (store, bucket) = store_or_skip!();
    store.ensure_bucket(&bucket).await.unwrap();

    assert!(
        store
            .list_dumps(&DeploymentId(Uuid::new_v4()))
            .await
            .unwrap()
            .is_empty()
    );
}
