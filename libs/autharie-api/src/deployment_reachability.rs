use autharie_telemetry::{Peer, TracedSend};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::pin::pin;
use std::str::FromStr;
use std::time::Duration;

use autharie_core::deployments::instance_health::{InstanceHealth, ProbeSource, probe_source};
use autharie_core::deployments::ports::DeploymentService;
use autharie_core::deployments::reachability_history::{
    PROBE_INTERVAL_SECONDS, ReachabilityCheck, opens_unreachable_signal,
};
use autharie_core::deployments::{Deployment, DeploymentId};
use autharie_core::signals::{Signal, SignalId, SignalKind, SignalSubject};
use chrono::{DateTime, Utc};
use futures::{Stream, StreamExt, stream};
use reqwest::{Certificate, Client};
use tokio::time::interval;
use tracing::{error, info, instrument, warn};
use uuid::Uuid;

use crate::{shutdown::Passes, state::AppState};

const EVERY: Duration = Duration::from_secs(PROBE_INTERVAL_SECONDS as u64);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// A deployment that does not answer takes the whole timeout, so probing one
/// at a time makes the pass, and the time between two checks, last minutes.
const PROBES_AT_ONCE: usize = 16;

fn health_path_for_kind(kind: &autharie_core::deployments::DeploymentKind) -> &'static str {
    match kind {
        // The webapp's nginx answers 200 to any path on the host, so "/health"
        // reports up while the API is down. The API serves its own health
        // under its root path, which the HTTPRoute sends to the API.
        autharie_core::deployments::DeploymentKind::Ferriskey => "/api/health/ready",
        autharie_core::deployments::DeploymentKind::Keycloak => "/health/ready",
    }
}

/// Where to connect instead of where a deployment's hostname resolves.
///
/// On the local stack a deployment's hostname resolves to 127.0.0.1 inside
/// the control plane's container -- the container itself -- while the gateway
/// that serves it listens on the host. Connecting through the host while
/// keeping the hostname for TLS and Host measures what production measures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeVia {
    host: String,
    port: u16,
}

impl FromStr for ProbeVia {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let invalid = || format!("`{value}` is not host:port, e.g. host.docker.internal:8444");

        let (host, port) = if let Some(rest) = value.strip_prefix('[') {
            let (host, rest) = rest.split_once(']').ok_or_else(invalid)?;
            (host, rest.strip_prefix(':').ok_or_else(invalid)?)
        } else {
            value.rsplit_once(':').ok_or_else(invalid)?
        };

        let port: u16 = port.parse().map_err(|_| invalid())?;

        if host.is_empty() || port == 0 || (!value.starts_with('[') && host.contains(':')) {
            return Err(invalid());
        }

        Ok(Self {
            host: host.to_string(),
            port,
        })
    }
}

impl ProbeVia {
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

#[derive(Clone)]
pub struct ProbeSettings {
    pub via: Option<ProbeVia>,
    pub ca: Option<Certificate>,
}

pub fn load_probe_ca(path: &str) -> Result<Certificate, String> {
    let pem = std::fs::read(path).map_err(|err| format!("cannot read {path}: {err}"))?;

    Certificate::from_pem(&pem).map_err(|err| format!("{path} is not a PEM certificate: {err}"))
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProbeTarget {
    pub url: String,
}

impl ProbeTarget {
    pub fn new(hostname: &str, path: &str, via: Option<&ProbeVia>) -> Self {
        let url = match via {
            Some(via) => format!("https://{hostname}:{}{path}", via.port()),
            None => format!("https://{hostname}{path}"),
        };

        Self { url }
    }
}

fn build_client(
    ca: Option<&Certificate>,
    overrides: &[(&str, &[SocketAddr])],
) -> Result<Client, reqwest::Error> {
    let mut builder = Client::builder().timeout(HTTP_TIMEOUT);

    if let Some(ca) = ca {
        builder = builder.add_root_certificate(ca.clone());
    }

    // reqwest ignores the port of an override address, which is why the
    // `via` port goes into the URL instead.
    for (hostname, addrs) in overrides {
        builder = builder.resolve_to_addrs(hostname, addrs);
    }

    builder.build()
}

const GATEWAY_PORT: u16 = 443;

trait PlaneResolver {
    async fn resolve(&self, host: &str) -> Vec<SocketAddr>;
}

struct SystemResolver;

impl PlaneResolver for SystemResolver {
    async fn resolve(&self, host: &str) -> Vec<SocketAddr> {
        match tokio::net::lookup_host((host, GATEWAY_PORT)).await {
            Ok(addrs) => addrs.collect(),
            Err(err) => {
                warn!(host, %err, "cannot resolve a data plane address, probing through public dns");
                Vec::new()
            }
        }
    }
}

/// Connecting to the data plane's own address keeps the probe independent of
/// public DNS caches, which can serve a stale or negative answer for minutes
/// after a record is published. The hostname stays in the URL, so SNI,
/// certificate verification and Host are unchanged.
async fn plane_overrides<R: PlaneResolver>(
    entries: &[(String, Option<&str>)],
    resolver: &R,
) -> Vec<(String, Vec<SocketAddr>)> {
    let mut resolved: HashMap<&str, Vec<SocketAddr>> = HashMap::new();
    let mut overrides = Vec::new();

    for (hostname, address) in entries {
        let Some(address) = address else { continue };

        if !resolved.contains_key(address) {
            let addrs = match address.parse::<IpAddr>() {
                Ok(ip) => vec![SocketAddr::new(ip, GATEWAY_PORT)],
                Err(_) => resolver.resolve(address).await,
            };
            resolved.insert(address, addrs);
        }

        let addrs = &resolved[address];
        if !addrs.is_empty() {
            overrides.push((hostname.clone(), addrs.clone()));
        }
    }

    overrides
}

async fn check_deployment_reachable(client: &Client, url: &str) -> bool {
    match client
        .get(url)
        .timeout(HTTP_TIMEOUT)
        .send_traced(Peer::External)
        .await
    {
        Ok(response) => response.status().is_success(),
        Err(_) => false,
    }
}

pub async fn run_deployment_reachability_probe(state: AppState, settings: ProbeSettings) {
    info!(via = ?settings.via, "starting deployment reachability probe");

    let mut passes = Passes::new(interval(EVERY));

    while passes.next().await {
        probe_deployments_once(&state, &settings).await;
    }
}

#[instrument(name = "deployment_reachability_probe", skip_all, fields(otel.kind = "internal"))]
async fn probe_deployments_once(state: &AppState, settings: &ProbeSettings) {
    let deployments = match state.service.list_all_live_deployments().await {
        Ok(deployments) => deployments,
        Err(err) => {
            error!(%err, "failed to list live deployments for reachability probe");
            return;
        }
    };

    let instance_health: HashMap<DeploymentId, InstanceHealth> =
        match state.service.list_instance_health().await {
            Ok(rows) => rows
                .into_iter()
                .map(|row| (row.deployment_id, row))
                .collect(),
            Err(err) => {
                error!(%err, "failed to load instance health for reachability probe");
                return;
            }
        };

    let Some(zone) = state.args.ovh.domain() else {
        return;
    };

    let hostnames: Vec<String> = deployments
        .iter()
        .map(|deployment| autharie_core::dns::hostname_for(&deployment.name.0, &zone))
        .collect();

    let overrides: Vec<(String, Vec<SocketAddr>)> = match &settings.via {
        Some(via) => match tokio::net::lookup_host((via.host(), via.port())).await {
            Ok(addrs) => {
                let addrs: Vec<SocketAddr> = addrs.collect();
                hostnames
                    .iter()
                    .map(|hostname| (hostname.clone(), addrs.clone()))
                    .collect()
            }
            Err(err) => {
                // Skipped rather than recorded: the address the probe was
                // told to use is missing, which says nothing about whether
                // any deployment is up.
                warn!(via = via.host(), %err, "cannot resolve the reachability probe address");
                return;
            }
        },
        None => {
            let planes = match state.service.dns_targets().await {
                Ok(targets) => targets,
                Err(err) => {
                    warn!(%err, "cannot list data plane addresses, probing through public dns");
                    Vec::new()
                }
            };
            let entries: Vec<(String, Option<&str>)> = deployments
                .iter()
                .zip(&hostnames)
                .map(|(deployment, hostname)| {
                    let address = planes
                        .iter()
                        .find(|(planned, _)| planned.id == deployment.id)
                        .map(|(_, address)| address.as_str());
                    (hostname.clone(), address)
                })
                .collect();
            plane_overrides(&entries, &SystemResolver).await
        }
    };
    let overrides: Vec<(&str, &[SocketAddr])> = overrides
        .iter()
        .map(|(hostname, addrs)| (hostname.as_str(), addrs.as_slice()))
        .collect();

    let client = match build_client(settings.ca.as_ref(), &overrides) {
        Ok(client) => client,
        Err(err) => {
            error!(%err, "failed to build the reachability probe client");
            return;
        }
    };

    let checks = deployments
        .into_iter()
        .zip(hostnames)
        .map(|(deployment, hostname)| {
            let (client, health) = (&client, instance_health.get(&deployment.id));
            async move {
                let now = Utc::now();
                let reachable = match probe_source(&deployment.network_access, health, now) {
                    ProbeSource::Unobserved => return None,
                    ProbeSource::InCluster { reachable } => reachable,
                    ProbeSource::Public => {
                        let health_path = health_path_for_kind(&deployment.kind);
                        let url =
                            ProbeTarget::new(&hostname, health_path, settings.via.as_ref()).url;

                        check_deployment_reachable(client, &url).await
                    }
                };
                Some((deployment, hostname, reachable, now))
            }
        });

    // The results are stored one at a time, so a pass holds one connection to
    // the database however many deployments are probed at once.
    let mut results = pin!(at_once(checks));
    while let Some(check) = results.next().await {
        if let Some((deployment, hostname, reachable, now)) = check {
            settle_check(state, &deployment, &hostname, reachable, now).await;
        }
    }
}

/// Runs the probes [`PROBES_AT_ONCE`] at a time and gives their results as
/// they come.
fn at_once<P: Future>(probes: impl Iterator<Item = P>) -> impl Stream<Item = P::Output> {
    stream::iter(probes).buffer_unordered(PROBES_AT_ONCE)
}

async fn settle_check(
    state: &AppState,
    deployment: &Deployment,
    hostname: &str,
    reachable: bool,
    now: DateTime<Utc>,
) {
    let dedup_key = format!("deployment-unreachable-{}", deployment.id.0);

    let check = ReachabilityCheck {
        deployment_id: deployment.id,
        checked_at: now,
        reachable,
    };

    if let Err(err) = state.service.record_reachability_check(check).await {
        error!(
            deployment_id = %deployment.id,
            %err,
            "failed to record reachability check"
        );
    }

    if reachable {
        if let Err(err) = state.service.close_signal(&dedup_key, now).await {
            error!(
                deployment_id = %deployment.id,
                %err,
                "failed to close deployment reachability signal"
            );
        }
        return;
    }

    let first = match state.service.first_reachability_checks(deployment.id).await {
        Ok(first) => first,
        Err(err) => {
            error!(
                deployment_id = %deployment.id,
                %err,
                "failed to read the first reachability checks"
            );
            return;
        }
    };

    if !opens_unreachable_signal(&first, now) {
        return;
    }

    let message = format!(
        "Deployment {} at {} did not respond to health check",
        deployment.name.0, hostname
    );

    let signal = Signal::open(
        SignalId(Uuid::new_v4()),
        SignalKind::DeploymentUnreachable,
        SignalSubject::Deployment { id: deployment.id },
        dedup_key,
        message,
        now,
    );

    if let Err(err) = state.service.write_signal(signal).await {
        error!(
            deployment_id = %deployment.id,
            %err,
            "failed to write deployment reachability signal"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use autharie_core::deployments::DeploymentKind;

    #[tokio::test(start_paused = true)]
    async fn deployments_that_hang_are_probed_together() {
        let began = tokio::time::Instant::now();

        let answered = at_once((0..40).map(|_| tokio::time::sleep(HTTP_TIMEOUT)))
            .count()
            .await;

        assert_eq!(answered, 40);
        assert_eq!(began.elapsed(), HTTP_TIMEOUT * 3);
    }

    struct FakeResolver(Vec<SocketAddr>);

    impl PlaneResolver for FakeResolver {
        async fn resolve(&self, _host: &str) -> Vec<SocketAddr> {
            self.0.clone()
        }
    }

    /// @spec-firstmin-4
    #[tokio::test]
    async fn an_ip_plane_address_is_connected_to_on_443_keeping_the_hostname_url() {
        let entries = vec![("a.example.fr".to_string(), Some("203.0.113.10"))];
        let overrides = plane_overrides(&entries, &FakeResolver(Vec::new())).await;

        assert_eq!(
            overrides,
            vec![(
                "a.example.fr".to_string(),
                vec!["203.0.113.10:443".parse().unwrap()]
            )]
        );
        assert_eq!(
            ProbeTarget::new("a.example.fr", "/api/health/ready", None).url,
            "https://a.example.fr/api/health/ready"
        );
    }

    /// @spec-firstmin-5
    #[tokio::test]
    async fn a_hostname_plane_address_is_connected_to_through_what_it_resolves_to() {
        let resolved: Vec<SocketAddr> = vec![
            "198.51.100.7:443".parse().unwrap(),
            "[2001:db8::7]:443".parse().unwrap(),
        ];
        let entries = vec![(
            "a.example.fr".to_string(),
            Some("c1.nodes.k8s.fr-par.scw.cloud"),
        )];
        let overrides = plane_overrides(&entries, &FakeResolver(resolved.clone())).await;

        assert_eq!(overrides, vec![("a.example.fr".to_string(), resolved)]);
    }

    /// @spec-firstmin-6
    #[tokio::test]
    async fn no_plane_address_or_no_resolution_means_public_dns() {
        let entries = vec![
            ("a.example.fr".to_string(), None),
            ("b.example.fr".to_string(), Some("unresolvable.example")),
        ];
        let overrides = plane_overrides(&entries, &FakeResolver(Vec::new())).await;

        assert!(overrides.is_empty());
    }

    #[test]
    fn health_path_is_correct_per_kind() {
        assert_eq!(
            health_path_for_kind(&DeploymentKind::Ferriskey),
            "/api/health/ready"
        );
        assert_eq!(
            health_path_for_kind(&DeploymentKind::Keycloak),
            "/health/ready"
        );
    }

    #[test]
    fn unset_via_probes_the_hostname_on_the_default_port() {
        let target = ProbeTarget::new("a.example.fr", "/api/health/ready", None);

        assert_eq!(target.url, "https://a.example.fr/api/health/ready");
    }

    #[test]
    fn via_keeps_the_hostname_and_moves_the_port_into_the_url() {
        let via: ProbeVia = "host.docker.internal:8444".parse().unwrap();
        let target = ProbeTarget::new("a.autharie.local", "/health/ready", Some(&via));

        assert_eq!(target.url, "https://a.autharie.local:8444/health/ready");
        assert_eq!(via.host(), "host.docker.internal");
        assert_eq!(via.port(), 8444);
    }

    #[test]
    fn via_accepts_an_ipv4_and_a_bracketed_ipv6_literal() {
        let v4: ProbeVia = "192.168.5.2:443".parse().unwrap();
        assert_eq!((v4.host(), v4.port()), ("192.168.5.2", 443));

        let v6: ProbeVia = "[::1]:8444".parse().unwrap();
        assert_eq!((v6.host(), v6.port()), ("::1", 8444));
    }

    #[test]
    fn via_rejects_what_is_not_host_and_port() {
        for bad in [
            "host",
            "host:",
            ":8444",
            "host:0",
            "host:99999",
            "host:abc",
            "::1:8444",
            "[::1]",
            "[::1:8444",
            "",
        ] {
            assert!(bad.parse::<ProbeVia>().is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn unset_settings_are_the_default_behaviour() {
        let args = crate::args::ReachabilityArgs::default();
        let settings = args.probe_settings().unwrap();

        assert!(settings.via.is_none());
        assert!(settings.ca.is_none());
    }

    #[test]
    fn invalid_settings_fail_with_the_variable_named() {
        let bad_via = crate::args::ReachabilityArgs {
            probe_via: "nope".to_string(),
            probe_ca_file: String::new(),
        };
        let err = bad_via.probe_settings().err().unwrap();
        assert!(err.starts_with("REACHABILITY_PROBE_VIA"), "{err}");

        let missing_ca = crate::args::ReachabilityArgs {
            probe_via: String::new(),
            probe_ca_file: "/nonexistent/ca.pem".to_string(),
        };
        let err = missing_ca.probe_settings().err().unwrap();
        assert!(err.starts_with("REACHABILITY_PROBE_CA_FILE"), "{err}");

        let dir = std::env::temp_dir().join(format!("probe-ca-{}", Uuid::new_v4()));
        std::fs::write(&dir, "not a certificate").unwrap();
        let junk_ca = crate::args::ReachabilityArgs {
            probe_via: String::new(),
            probe_ca_file: dir.to_string_lossy().into_owned(),
        };
        let err = junk_ca.probe_settings().err().unwrap();
        std::fs::remove_file(&dir).unwrap();
        assert!(err.starts_with("REACHABILITY_PROBE_CA_FILE"), "{err}");
    }

    #[test]
    fn probe_runs_every_interval_the_history_counts_in() {
        assert_eq!(EVERY.as_secs(), 60);
    }

    #[test]
    fn dedup_key_format_is_stable() {
        let id = Uuid::nil();
        let dedup_key = format!("deployment-unreachable-{}", id);

        assert_eq!(
            dedup_key,
            "deployment-unreachable-00000000-0000-0000-0000-000000000000"
        );
    }
}
