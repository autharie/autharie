//! Making sure the bucket archives go into exists, and carries the rules every
//! bucket this platform writes to must carry.
//!
//! Done by the control plane rather than by a data plane, and that is not a
//! contradiction of who writes archives. A data plane writes into a prefix
//! with credentials scoped to it; creating the bucket and setting its
//! lifecycle needs credentials no tenant workload ever holds, and happens
//! once. Splitting those two is the point.

use std::{future::Future, sync::Arc, time::Duration};

use autharie_core::{
    AnnouncementImages, ArchiveConfig, ArchiveStore, PortalImages,
    backups::{BucketName, ObjectStoreError, ports::BackupStoreAdmin},
    dataplane::credential::SecretString,
};
use autharie_s3::{
    ObjectStoreConfig, S3AnnouncementImageStore, S3ObjectStore, S3PortalImageStore, STARTUP_GRACE,
    StoreEncryption,
};
use tracing::{error, info, warn};

use crate::args::{Args, ObjectStoreArgs};

/// How long to wait between attempts while the store is still coming up.
const RETRY_INTERVAL: Duration = Duration::from_secs(3);

impl ObjectStoreArgs {
    pub fn archive_store(&self) -> Option<ArchiveStore> {
        match self.config() {
            Some(Ok(config)) => Some(ArchiveStore {
                endpoint: config
                    .endpoint
                    .filter(|endpoint| !endpoint.trim().is_empty()),
                region: config.region,
                access_key_id: config.access_key_id,
                secret_access_key: SecretString::new(config.secret_access_key),
            }),
            _ => None,
        }
    }

    /// `None` when archiving is switched off, which is what an empty bucket
    /// name means. An empty endpoint means AWS, and those two are different
    /// questions that a single "is it configured" flag would conflate.
    pub fn config(&self) -> Option<Result<ObjectStoreConfig, ObjectStoreError>> {
        self.config_for(&self.bucket)
    }

    /// `None` when announcement images are switched off, which is what an
    /// empty bucket name means here too. Sharing the archive bucket is
    /// refused: its rules are written for backups, and one mistake on it
    /// would put archives and public images side by side.
    pub fn announcement_image_config(&self) -> Option<Result<ObjectStoreConfig, ObjectStoreError>> {
        if self.announcement_image_bucket.trim() == self.bucket.trim()
            && !self.bucket.trim().is_empty()
        {
            return Some(Err(ObjectStoreError::InvalidBucketName {
                value: self.announcement_image_bucket.clone(),
                reason: "announcement images cannot share the archive bucket".to_string(),
            }));
        }

        self.config_for(&self.announcement_image_bucket)
    }

    fn config_for(&self, bucket: &str) -> Option<Result<ObjectStoreConfig, ObjectStoreError>> {
        if bucket.trim().is_empty() {
            return None;
        }

        let encryption = match StoreEncryption::parse(&self.encryption) {
            Ok(encryption) => encryption,
            // Refused rather than defaulted. An installation that asked for a
            // provider key and silently got the store's own would believe
            // something untrue about its own bucket.
            Err(reason) => {
                return Some(Err(ObjectStoreError::InvalidBucketName {
                    value: self.encryption.clone(),
                    reason,
                }));
            }
        };

        Some(
            BucketName::new(bucket.to_string()).map(|bucket| ObjectStoreConfig {
                endpoint: self.endpoint.clone(),
                region: self.region.clone(),
                access_key_id: self.access_key_id.clone(),
                secret_access_key: self.secret_access_key.clone(),
                force_path_style: self.force_path_style,
                bucket,
                encryption,
            }),
        )
    }
}

impl ObjectStoreArgs {
    /// What a deployment has to be told about where its archives go.
    ///
    /// A bucket that cannot be addressed reads as no bucket rather than
    /// failing here: [`ensure_archive_bucket`] is the one place that reports
    /// it, once, instead of every caller learning to.
    pub fn archive_config(&self) -> ArchiveConfig {
        match self.config() {
            Some(Ok(config)) => ArchiveConfig {
                bucket: Some(config.bucket),
                encryption: config.encryption,
            },
            _ => ArchiveConfig::default(),
        }
    }
}

/// Creates the archive bucket if it is not there, retrying while the store
/// comes up alongside us.
///
/// Never blocks the control plane from serving. A store that is unreachable
/// stops backups, not authentication, and refusing to start would turn one
/// outage into two. It is loud instead: an installation that archives nowhere
/// has to be visible in the logs from the first line, because the alternative
/// is finding out during a restore.
pub async fn ensure_archive_bucket(args: Arc<Args>) {
    ensure_archive_bucket_within(args, STARTUP_GRACE).await
}

/// [`ensure_archive_bucket`] with the window it keeps retrying in spelled out.
///
/// Exists so a test can assert what happens when the store never comes up
/// without waiting the real grace to find out. A timeout that cannot be
/// shortened is a timeout nothing covers.
pub async fn ensure_archive_bucket_within(args: Arc<Args>, grace: Duration) {
    let config = match args.object_store.config() {
        None => {
            warn!("no archive bucket is configured: this installation backs up nothing");
            return;
        }
        Some(Err(error)) => {
            error!(%error, "the configured archive bucket cannot be addressed");
            return;
        }
        Some(Ok(config)) => config,
    };

    let bucket = config.bucket.clone();
    let store = S3ObjectStore::new(config);

    match retrying(&bucket, grace, || store.ensure_bucket(&bucket)).await {
        Ok(()) => info!(bucket = bucket.as_str(), "archives have somewhere to go"),
        Err(error) => error!(
            bucket = bucket.as_str(),
            %error,
            "the archive bucket could not be reached: nothing will be backed up until it can"
        ),
    }
}

async fn retrying<F, Fut>(
    bucket: &BucketName,
    grace: Duration,
    mut attempt: F,
) -> Result<(), ObjectStoreError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(), ObjectStoreError>>,
{
    let deadline = tokio::time::Instant::now() + grace;

    loop {
        match attempt().await {
            Ok(()) => return Ok(()),
            Err(error) if tokio::time::Instant::now() < deadline => {
                info!(bucket = bucket.as_str(), %error, "the object store is not up yet, trying again");
                tokio::time::sleep(RETRY_INTERVAL).await;
            }
            Err(error) => return Err(error),
        }
    }
}

pub fn archive_store(args: &Args) -> Option<S3ObjectStore> {
    match args.object_store.config() {
        Some(Ok(config)) => Some(S3ObjectStore::new(config)),
        _ => None,
    }
}

/// Where announcement images are kept, as this installation was configured.
///
/// Reports a bucket that is off or cannot be addressed once, here, and hands
/// back a store that answers "unavailable" rather than failing the start.
pub fn announcement_images(args: &Args) -> AnnouncementImages {
    match args.object_store.announcement_image_config() {
        None => {
            warn!("no announcement image bucket is configured: announcements carry no image");
            AnnouncementImages::Unconfigured
        }
        Some(Err(error)) => {
            error!(%error, "the configured announcement image bucket cannot be used: announcements carry no image");
            AnnouncementImages::Unconfigured
        }
        Some(Ok(config)) => AnnouncementImages::S3(S3AnnouncementImageStore::new(config)),
    }
}

/// Where portal images are kept: the bucket of the announcement images, under
/// its own key prefix, so the same setting switches both on and off.
pub fn portal_images(args: &Args) -> PortalImages {
    match args.object_store.announcement_image_config() {
        Some(Ok(config)) => PortalImages::S3(S3PortalImageStore::new(config)),
        _ => {
            warn!("no image bucket is usable: portal pages carry no uploaded image");
            PortalImages::Unconfigured
        }
    }
}

/// Creates the announcement image bucket if it is not there, with the same
/// patience as [`ensure_archive_bucket`] and the same refusal to block the
/// control plane over it.
pub async fn ensure_announcement_image_bucket(args: Arc<Args>) {
    ensure_announcement_image_bucket_within(args, STARTUP_GRACE).await
}

pub async fn ensure_announcement_image_bucket_within(args: Arc<Args>, grace: Duration) {
    let Some(Ok(config)) = args.object_store.announcement_image_config() else {
        return;
    };

    let bucket = config.bucket.clone();
    let store = S3AnnouncementImageStore::new(config);

    match retrying(&bucket, grace, || store.ensure_bucket()).await {
        Ok(()) => info!(
            bucket = bucket.as_str(),
            "announcement images have somewhere to go"
        ),
        Err(error) => error!(
            bucket = bucket.as_str(),
            %error,
            "the announcement image bucket could not be reached: uploads fail until it can"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @spec-dparch-3
    #[test]
    fn an_empty_bucket_gives_the_clusters_no_archive_store() {
        let args = ObjectStoreArgs {
            bucket: " ".to_string(),
            ..ObjectStoreArgs::default()
        };

        assert!(args.archive_store().is_none());
    }

    /// @spec-dparch-1
    #[test]
    fn the_clusters_get_the_control_plane_store_and_key() {
        let args = ObjectStoreArgs {
            endpoint: Some("https://s3.fr-par.scw.cloud".to_string()),
            region: "fr-par".to_string(),
            secret_access_key: "the-secret".to_string(),
            ..ObjectStoreArgs::default()
        };

        let store = args.archive_store().expect("archiving is on");
        assert_eq!(
            store.endpoint.as_deref(),
            Some("https://s3.fr-par.scw.cloud")
        );
        assert_eq!(store.region, "fr-par");
        assert_eq!(store.access_key_id, "autharie");
        assert_eq!(store.secret_access_key.expose(), "the-secret");
    }

    #[test]
    fn an_empty_bucket_name_switches_archiving_off() {
        let args = ObjectStoreArgs {
            bucket: "  ".to_string(),
            ..ObjectStoreArgs::default()
        };

        assert!(args.config().is_none());
    }

    #[test]
    fn an_absent_endpoint_still_configures_a_store() {
        let args = ObjectStoreArgs {
            endpoint: None,
            ..ObjectStoreArgs::default()
        };

        let config = args
            .config()
            .expect("archiving is on")
            .expect("the bucket is valid");
        assert!(config.endpoint.is_none());
        assert_eq!(config.bucket.as_str(), "autharie-backups");
    }

    #[test]
    fn announcement_images_go_to_a_bucket_of_their_own() {
        let config = ObjectStoreArgs::default()
            .announcement_image_config()
            .expect("images are on")
            .expect("the bucket is valid");

        assert_eq!(config.bucket.as_str(), "autharie-announcements");
    }

    #[test]
    fn an_empty_image_bucket_switches_images_off_and_leaves_archiving_on() {
        let args = ObjectStoreArgs {
            announcement_image_bucket: " ".to_string(),
            ..ObjectStoreArgs::default()
        };

        assert!(args.announcement_image_config().is_none());
        assert!(args.config().is_some());
    }

    #[test]
    fn announcement_images_never_share_the_archive_bucket() {
        let args = ObjectStoreArgs {
            announcement_image_bucket: "autharie-backups".to_string(),
            ..ObjectStoreArgs::default()
        };

        assert!(
            args.announcement_image_config()
                .expect("images were asked for")
                .is_err()
        );
    }

    #[test]
    fn a_bucket_name_no_store_would_accept_is_reported_rather_than_used() {
        let args = ObjectStoreArgs {
            bucket: "Not A Bucket".to_string(),
            ..ObjectStoreArgs::default()
        };

        assert!(args.config().expect("archiving is on").is_err());
    }
}
