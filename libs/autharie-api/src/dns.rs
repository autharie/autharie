//! Publishing a deployment's own DNS record.
//!
//! Two moments write one: placement, where the address is usually already
//! known, and deletion, which always removes it outright. A sweep beside the
//! server catches up whatever placement could not -- most often a dedicated
//! data plane that had not heartbeated yet when its first deployment landed.
//!
//! Best-effort throughout, like the object store and key manager next door:
//! an installation that never configured OVH gets no hostname for any
//! deployment, and one that did gets a hostname a little late rather than a
//! failed request.

use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use autharie_core::{
    dataplane::value_objects::DataPlaneId,
    deployments::Deployment,
    dns::{DnsProvider, hostname_for},
};
use autharie_ovh::OvhDnsProvider;
use tokio::time::interval;
use tracing::{error, info, instrument, warn};

use crate::{shutdown::Passes, state::AppState};

/// How often the sweep catches up records placement could not write yet.
///
/// Minutes, not seconds: a hostname arriving a little after a dedicated data
/// plane's first heartbeat is expected, and a tighter interval only spends
/// more of this installation's OVH rate limit finding out nothing changed.
const SWEEP_EVERY: Duration = Duration::from_secs(5 * 60);

fn provider(state: &AppState) -> Option<OvhDnsProvider> {
    let config = state.args.ovh.config()?;

    match OvhDnsProvider::new(config) {
        Ok(provider) => Some(provider),
        Err(error) => {
            error!(%error, "the DNS provider client could not be built");
            None
        }
    }
}

/// Creates or updates one deployment's own record, if this installation
/// publishes DNS and its data plane's address is already known.
///
/// Meant to be spawned rather than awaited by the caller whose response does
/// not depend on it: a deployment is placed whether or not this succeeds,
/// and a data plane with no address yet is caught up by
/// [`reconcile_dns_records`] instead of blocking placement on it.
pub async fn reconcile_deployment(state: AppState, deployment: Deployment) {
    let Some(provider) = provider(&state) else {
        return;
    };

    let address = match state
        .service
        .dataplane_gateway_address(deployment.dataplane_id)
        .await
    {
        Ok(Some(address)) => address,
        // Not known yet, or the read itself failed -- either way there is
        // nothing to point a record at right now, and the sweep will find it
        // once there is.
        Ok(None) => return,
        Err(error) => {
            warn!(%error, deployment_id = %deployment.id, "could not look up this deployment's data plane");
            return;
        }
    };

    let hostname = hostname_for(&deployment.name.0, provider.zone());

    match provider.upsert_record(&hostname, &address).await {
        Ok(()) => info!(%hostname, %address, "published a DNS record"),
        Err(error) => warn!(%hostname, %error, "could not publish a DNS record yet"),
    }
}

/// Removes one deployment's own record. Same shape as
/// [`reconcile_deployment`]: spawned, best-effort, never something a caller
/// waits on.
pub async fn remove_deployment(state: AppState, deployment: Deployment) {
    let Some(provider) = provider(&state) else {
        return;
    };

    let hostname = hostname_for(&deployment.name.0, provider.zone());

    match provider.delete_record(&hostname).await {
        Ok(()) => info!(%hostname, "removed a DNS record"),
        Err(error) => warn!(%hostname, %error, "could not remove a DNS record"),
    }
}

/// Catches up whatever [`reconcile_deployment`] could not do immediately.
///
/// Runs beside the server, the same shape as `purge_deleted_deployments`:
/// nothing a caller does should be the thing that finally gets a deployment
/// its hostname. Exits rather than looping when this installation was never
/// given a zone -- there is nothing for it to ever catch up.
pub async fn reconcile_dns_records(state: AppState) {
    let Some(provider) = provider(&state) else {
        info!("no DNS zone is configured: deployments will get no hostname of their own");
        return;
    };

    info!(zone = provider.zone(), "reconciling DNS records");

    let mut passes = Passes::new(interval(SWEEP_EVERY));

    while passes.next().await {
        reconcile_dns_records_once(&state, &provider).await;
    }
}

#[instrument(name = "reconcile_dns_records", skip_all, fields(otel.kind = "internal"))]
async fn reconcile_dns_records_once(state: &AppState, provider: &OvhDnsProvider) {
    let targets = match state.service.dns_targets().await {
        Ok(targets) => targets,
        Err(error) => {
            error!(%error, "could not list this installation's DNS targets");
            return;
        }
    };

    for (deployment, address) in targets {
        let hostname = hostname_for(&deployment.name.0, provider.zone());

        if let Err(error) = provider.upsert_record(&hostname, &address).await {
            warn!(%hostname, %error, "could not publish a DNS record during reconciliation");
        }
    }
}

/// How long a plane whose records could not all be published waits before a
/// heartbeat tries again. Heartbeats come every few seconds, and a plane that
/// never gets an address (a customer cluster) would otherwise list every DNS
/// target on each one.
const RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Publication {
    done: HashSet<DataPlaneId>,
    in_flight: HashSet<DataPlaneId>,
    last_attempt: HashMap<DataPlaneId, Instant>,
}

/// Which data planes have had all their records published by this process.
#[derive(Default)]
pub struct PublishedPlanes(Mutex<Publication>);

impl PublishedPlanes {
    fn lock(&self) -> std::sync::MutexGuard<'_, Publication> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `true` when the caller should publish this plane now: it is not done,
    /// not being published by a concurrent heartbeat, and its last attempt is
    /// at least [`RETRY_AFTER`] old.
    fn claim(&self, dataplane_id: DataPlaneId, now: Instant) -> bool {
        let mut state = self.lock();

        if state.done.contains(&dataplane_id) || state.in_flight.contains(&dataplane_id) {
            return false;
        }
        if let Some(last) = state.last_attempt.get(&dataplane_id)
            && now.saturating_duration_since(*last) < RETRY_AFTER
        {
            return false;
        }

        state.in_flight.insert(dataplane_id);
        state.last_attempt.insert(dataplane_id, now);
        true
    }

    fn finish(&self, dataplane_id: DataPlaneId, complete: bool) {
        let mut state = self.lock();

        state.in_flight.remove(&dataplane_id);

        if complete {
            state.done.insert(dataplane_id);
            state.last_attempt.remove(&dataplane_id);
        }
    }
}

static PUBLISHED: OnceLock<PublishedPlanes> = OnceLock::new();

/// Publishes a data plane's records on its first heartbeat, in the
/// background so the heartbeat response never waits on the DNS provider.
pub fn publish_on_heartbeat(state: &AppState, dataplane_id: DataPlaneId) {
    let published = PUBLISHED.get_or_init(Default::default);

    if !published.claim(dataplane_id, Instant::now()) {
        return;
    }

    let state = state.clone();

    tokio::spawn(async move {
        let complete = match provider(&state) {
            Some(provider) => match state.service.dns_targets().await {
                Ok(targets) => {
                    let targets: Vec<(String, String)> = targets
                        .into_iter()
                        .filter(|(deployment, _)| deployment.dataplane_id == dataplane_id)
                        .map(|(deployment, address)| (deployment.name.0, address))
                        .collect();

                    publish_targets(&provider, &targets).await
                }
                Err(error) => {
                    error!(%error, "could not list this installation's DNS targets");
                    false
                }
            },
            None => false,
        };

        published.finish(dataplane_id, complete);
    });
}

/// `true` only when there was at least one target and every upsert succeeded.
async fn publish_targets<P: DnsProvider>(provider: &P, targets: &[(String, String)]) -> bool {
    let mut complete = !targets.is_empty();

    for (name, address) in targets {
        let hostname = hostname_for(name, provider.zone());

        match provider.upsert_record(&hostname, address).await {
            Ok(()) => info!(%hostname, %address, "published a DNS record on heartbeat"),
            Err(error) => {
                warn!(%hostname, %error, "could not publish a DNS record on heartbeat");
                complete = false;
            }
        }
    }

    complete
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use autharie_core::dns::DnsError;
    use uuid::Uuid;

    use super::*;

    #[derive(Default)]
    struct FakeDns {
        upserts: Mutex<Vec<(String, String)>>,
        fail: bool,
    }

    impl DnsProvider for FakeDns {
        fn zone(&self) -> &str {
            "autharie.fr"
        }

        async fn upsert_record(&self, hostname: &str, target: &str) -> Result<(), DnsError> {
            self.upserts
                .lock()
                .unwrap()
                .push((hostname.to_string(), target.to_string()));

            if self.fail {
                return Err(DnsError::ProviderUnavailable {
                    reason: "down".to_string(),
                });
            }

            Ok(())
        }

        async fn delete_record(&self, _hostname: &str) -> Result<(), DnsError> {
            Ok(())
        }
    }

    fn plane() -> DataPlaneId {
        DataPlaneId(Uuid::new_v4())
    }

    async fn heartbeat(
        published: &PublishedPlanes,
        dns: &FakeDns,
        id: DataPlaneId,
        targets: &[(String, String)],
        at: Instant,
    ) {
        if published.claim(id, at) {
            let complete = publish_targets(dns, targets).await;
            published.finish(id, complete);
        }
    }

    fn one_target() -> Vec<(String, String)> {
        vec![("shop".to_string(), "203.0.113.10".to_string())]
    }

    /// @spec-firstmin-1
    #[tokio::test]
    async fn a_first_heartbeat_upserts_each_record() {
        let published = PublishedPlanes::default();
        let dns = FakeDns::default();
        let targets = vec![
            ("shop".to_string(), "203.0.113.10".to_string()),
            ("blog".to_string(), "203.0.113.10".to_string()),
        ];

        heartbeat(&published, &dns, plane(), &targets, Instant::now()).await;

        assert_eq!(dns.upserts.lock().unwrap().len(), 2);
    }

    /// @spec-firstmin-2
    #[tokio::test]
    async fn a_second_heartbeat_makes_no_dns_call() {
        let published = PublishedPlanes::default();
        let dns = FakeDns::default();
        let id = plane();

        let start = Instant::now();

        heartbeat(&published, &dns, id, &one_target(), start).await;
        heartbeat(&published, &dns, id, &one_target(), start + RETRY_AFTER).await;

        assert_eq!(dns.upserts.lock().unwrap().len(), 1);
    }

    /// @spec-firstmin-3
    #[tokio::test]
    async fn a_plane_with_no_address_is_tried_again() {
        let published = PublishedPlanes::default();
        let dns = FakeDns::default();
        let id = plane();

        let start = Instant::now();

        heartbeat(&published, &dns, id, &[], start).await;
        assert!(dns.upserts.lock().unwrap().is_empty());

        heartbeat(&published, &dns, id, &one_target(), start + RETRY_AFTER).await;
        assert_eq!(dns.upserts.lock().unwrap().len(), 1);
    }

    /// @spec-firstmin-3
    #[tokio::test]
    async fn a_failed_upsert_is_tried_again() {
        let published = PublishedPlanes::default();
        let dns = FakeDns {
            fail: true,
            ..Default::default()
        };
        let id = plane();

        let start = Instant::now();

        heartbeat(&published, &dns, id, &one_target(), start).await;
        heartbeat(&published, &dns, id, &one_target(), start + RETRY_AFTER).await;

        assert_eq!(dns.upserts.lock().unwrap().len(), 2);
    }

    /// @spec-firstmin-3
    #[tokio::test]
    async fn a_plane_that_failed_waits_before_trying_again() {
        let published = PublishedPlanes::default();
        let dns = FakeDns::default();
        let id = plane();
        let start = Instant::now();

        heartbeat(&published, &dns, id, &[], start).await;
        heartbeat(
            &published,
            &dns,
            id,
            &one_target(),
            start + Duration::from_secs(3),
        )
        .await;

        assert!(dns.upserts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_concurrent_heartbeat_does_not_claim_twice() {
        let published = PublishedPlanes::default();
        let id = plane();

        let now = Instant::now();

        assert!(published.claim(id, now));
        assert!(!published.claim(id, now + RETRY_AFTER));
    }
}
