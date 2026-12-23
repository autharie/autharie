pub mod archive;
pub mod crds;
pub mod dataplane_upgrade;
pub mod dataplane_upgrade_controller;
pub mod dump_restore;
pub mod dumps;
pub mod edge;
pub mod ferriskey_admin;
pub mod ferriskey_admin_access;
pub mod ferriskey_admin_user;
pub mod ferriskey_agents;
pub mod ferriskey_application;
pub mod ferriskey_clients;
pub mod ferriskey_email_template;
pub mod ferriskey_iam;
pub mod ferriskey_organisation;
pub mod ferriskey_portal_page;
pub mod ferriskey_portal_themes;
pub mod ferriskey_realm;
pub mod ferriskey_role;
pub mod ferriskey_smtp;
pub mod ferriskey_theme;
pub mod ferriskey_user;
pub mod ferriskey_webhooks;
pub mod identity_instance;
pub mod identity_instance_backup;
pub mod identity_instance_upgrade;
pub mod kube_agents;
pub mod kube_iam;
pub mod kube_smtp;
pub mod kube_webhooks;
pub mod manifest_store;
pub mod server_discovery;
pub mod shared_database;
#[cfg(test)]
pub(crate) mod test_support;
mod upgrade_backup;

use futures::try_join;
use tokio::signal::unix::{SignalKind, signal};

use crate::domain::OperatorError;

const TIME_TO_STOP: std::time::Duration = std::time::Duration::from_secs(10);

pub async fn run() -> Result<(), OperatorError> {
    // Read before anything watches. A data plane that archives nothing is a
    // decision somebody can make, and it is a different one from a store being
    // unreachable, so it is said once here rather than discovered per instance.
    let store = archive::ArchiveStore::from_env();
    match &store {
        Some(store) => tracing::info!(
            endpoint = store.endpoint_url.as_deref().unwrap_or("aws"),
            "archives from this data plane go to this store"
        ),
        None => tracing::warn!("no object store is configured: this data plane archives nothing"),
    }

    let manifests: std::sync::Arc<dyn identity_instance_backup::ArchiveObjects> = match &store {
        Some(store) => std::sync::Arc::new(manifest_store::S3ManifestWriter::new(store)),
        None => std::sync::Arc::new(NoManifests),
    };

    match kube::Client::try_default().await {
        Ok(client) => {
            crds::apply_crds(&client).await;
        }
        Err(error) => tracing::error!(%error, "no Kubernetes client to apply the CRDs with"),
    }

    // Each controller stops on SIGTERM by itself, after the reconciles under
    // way. A process that is PID 1 gets no default handling, and would go on
    // next to its replacement until Kubernetes kills it.
    let controllers = async {
        try_join!(
            identity_instance::run(),
            identity_instance_upgrade::run(),
            identity_instance_backup::run(manifests),
            dataplane_upgrade_controller::run(),
        )
    };

    tokio::select! {
        stopped = controllers => {
            stopped?;
            tracing::info!("every controller has stopped");
        }
        () = too_long_after_sigterm() => {
            tracing::warn!("a controller was still busy when its time to stop ran out");
        }
    }
    Ok(())
}

/// A controller that waits for an API server that does not answer would hold
/// the process for as long.
async fn too_long_after_sigterm() {
    match signal(SignalKind::terminate()) {
        Ok(mut sigterm) => {
            sigterm.recv().await;
            tokio::time::sleep(TIME_TO_STOP).await;
        }
        Err(error) => {
            tracing::error!(%error, "SIGTERM cannot be listened to");
            std::future::pending().await
        }
    }
}

/// What writes manifests when there is nowhere to write them.
///
/// Refuses rather than succeeding quietly. The caller treats a failed manifest
/// as a warning beside a successful archive, which is the right handling; a
/// writer that returned `Ok` would report a manifest that does not exist.
struct NoManifests;

#[async_trait::async_trait]
impl identity_instance_backup::ArchiveObjects for NoManifests {
    async fn write(&self, _: &str, _: &str, _: Vec<u8>) -> Result<(), OperatorError> {
        Err(OperatorError::Configuration {
            message: "no object store is configured for this data plane".to_string(),
        })
    }

    /// No store, no measurement. `None` is exactly the right answer here: the
    /// size is unknown, not zero.
    async fn measure(&self, _: &str, _: &str) -> Option<u64> {
        None
    }
}
