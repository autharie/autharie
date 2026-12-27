use std::{
    cell::RefCell,
    io,
    sync::{
        Mutex, Once,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        bootstrap::BootstrapTarget,
        cloud_provider::{
            CatalogError, ControlPlaneKind, ControlPlaneOffer, ControlPlaneOfferId,
            CredentialVerifier, Money, NodeOffer, NodeType, Provider, ProviderCatalog,
            ProviderOffers,
        },
        cluster_profile::{ClusterMode, ClusterProfile, Replication},
        credential::{CloudCredentialId, CredentialError, ScopeCheck, SecretString},
        entities::DataPlane,
        herald_identity::HeraldBinding,
        inventory::{ProvisionedResource, ResourceKind},
        provisioner::{ClusterProvisioner, ProvisionError, ProvisionRequest, ProvisionTarget},
        shape::{ClusterShape, PlatformNodeCatalog},
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, DeploymentResources, Region},
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
};
use httpmock::{
    Method::{DELETE, GET, PATCH, POST},
    MockServer,
    prelude::HttpMockRequest,
};
use uuid::Uuid;

use crate::{
    PlatformAccount, PlatformClusters, ScalewayCatalog, ScalewayConfig, ScalewayPlatformCatalog,
    ScalewayProvisioner, ScalewayVerifier,
    fakes::{FakeBootstrapper, FakeInventory, FakeRepository, FakeStore},
};

mod adoption;
mod resilience;

const SECRET_KEY: &str = "SECRETKEYVALUE-0f3a";
const KUBECONFIG: &str = "apiVersion: v1\ntoken: KUBECONFIGTOKEN-77b1\n";
const GIB: u64 = 1024 * 1024 * 1024;

fn secret_json() -> String {
    format!(r#"{{"access_key":"SCWACCESSKEY","secret_key":"{SECRET_KEY}","project_id":"proj-1"}}"#)
}

/// The verifier has to name the key in the path it reads. Its tests use another
/// one, because the log capture is shared by every test of this file.
fn verified_json() -> String {
    secret_json().replace("SCWACCESSKEY", "SCWVERIFIEDKEY")
}

fn config(server: &MockServer) -> ScalewayConfig {
    ScalewayConfig {
        base_url: server.base_url(),
        poll_interval: Duration::ZERO,
        poll_attempts: 3,
        retry_delay: Duration::ZERO,
        ..ScalewayConfig::default()
    }
}

fn offers() -> ProviderOffers {
    ProviderOffers {
        control_planes: vec![
            ControlPlaneOffer {
                id: ControlPlaneOfferId::new("kapsule"),
                kind: ControlPlaneKind::Mutualized,
                monthly_price: Money::ZERO,
            },
            ControlPlaneOffer {
                id: ControlPlaneOfferId::new("kapsule-dedicated-4"),
                kind: ControlPlaneKind::Dedicated,
                monthly_price: Money::new(10_800),
            },
        ],
        node_types: vec![
            NodeOffer {
                node_type: NodeType::new("PRO2-S"),
                monthly_price: Money::new(7_200),
            },
            NodeOffer {
                node_type: NodeType::new("PRO2-M"),
                monthly_price: Money::new(14_400),
            },
        ],
    }
}

fn profile(control_plane: &str, node_type: &str) -> ClusterProfile {
    ClusterProfile::new(
        ClusterMode::Standard,
        offers()
            .control_plane(&ControlPlaneOfferId::new(control_plane))
            .cloned()
            .expect("control plane in the test catalog"),
        NodeType::new(node_type),
        2,
        4,
        Replication::new(2).expect("replication"),
        &offers(),
    )
    .expect("profile")
}

struct Harness {
    provisioner: ScalewayProvisioner<FakeStore, FakeInventory, FakeRepository, FakeBootstrapper>,
    inventory: FakeInventory,
    bootstrapper: FakeBootstrapper,
    credential_id: CloudCredentialId,
    organisation_id: OrganisationId,
    data_plane_id: DataPlaneId,
}

fn harness(server: &MockServer, data_plane: Option<DataPlane>) -> Harness {
    harness_with(data_plane, config(server))
}

fn harness_with(data_plane: Option<DataPlane>, config: ScalewayConfig) -> Harness {
    capture();
    let inventory = FakeInventory::default();
    let bootstrapper = FakeBootstrapper::new(inventory.clone());
    let provisioner = ScalewayProvisioner::new(
        config,
        FakeStore {
            secret: secret_json(),
        },
        inventory.clone(),
        FakeRepository { data_plane },
        bootstrapper.clone(),
    )
    .expect("provisioner");
    Harness {
        provisioner,
        inventory,
        bootstrapper,
        credential_id: CloudCredentialId(Uuid::new_v4()),
        organisation_id: OrganisationId(Uuid::new_v4()),
        data_plane_id: DataPlaneId(Uuid::new_v4()),
    }
}

impl Harness {
    fn request(&self, profile: ClusterProfile) -> ProvisionRequest {
        ProvisionRequest {
            data_plane_id: self.data_plane_id,
            owner: Some(self.organisation_id),
            region: Region::new("fr-par"),
            minimum: DeploymentResources::DEFAULT,
            target: ProvisionTarget::Customer {
                credential_id: self.credential_id,
                profile,
                deployment_id: DeploymentId(Uuid::new_v4()),
            },
        }
    }
}

fn customer_data_plane(id: DataPlaneId, credential_id: CloudCredentialId) -> DataPlane {
    let mut data_plane = DataPlane::new(
        DataPlaneAllocation::Customer {
            organisation_id: OrganisationId(Uuid::new_v4()),
            deployment_id: DeploymentId(Uuid::new_v4()),
            credential_id,
        },
        Region::new("fr-par"),
        Capacity::new(1000, 1024, 1).expect("capacity"),
    );
    data_plane.id = id;
    data_plane
}

fn resource(kind: ResourceKind, id: &str) -> ProvisionedResource {
    ProvisionedResource {
        kind,
        provider_id: id.to_string(),
    }
}

fn mock_servers(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/instance/v1/zones/fr-par-1/products/servers")
            .header("x-auth-token", SECRET_KEY);
        then.status(200).json_body(serde_json::json!({
            "servers": {
                "PRO2-S": {"hourly_price": 0.1, "ncpus": 4, "ram": 16 * GIB},
                "PRO2-M": {"hourly_price": 0.2, "ncpus": 8, "ram": 32 * GIB},
                "DEV1-S": {"hourly_price": 0.01, "ncpus": 2, "ram": 2 * GIB}
            }
        }));
    });
}

fn mock_creation(server: &MockServer) {
    mock_servers(server);
    server.mock(|when, then| {
        when.method(POST)
            .path("/vpc/v2/regions/fr-par/private-networks")
            .json_body_partial(r#"{"project_id":"proj-1"}"#);
        then.status(200)
            .json_body(serde_json::json!({"id": "pn-1"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/versions");
        then.status(200).json_body(serde_json::json!({
            "versions": [{"name": "1.30.2"}, {"name": "1.31.4"}, {"name": "1.9.9"}]
        }));
    });
    server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters")
            .json_body_partial(
                r#"{"version":"1.31.4","type":"kapsule-dedicated-4","private_network_id":"pn-1","project_id":"proj-1"}"#,
            );
        then.status(200).json_body(
            serde_json::json!({"id": "cl-1", "status": "creating", "type": "kapsule-dedicated-4"}),
        );
    });
}

fn mock_pool_creation(server: &MockServer) {
    server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools")
            .json_body_partial(
                r#"{"node_type":"PRO2-S","size":2,"min_size":2,"max_size":4,"autoscaling":true,"zone":"fr-par-1"}"#,
            );
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "scaling"}));
    });
}

fn mock_deletions(server: &MockServer) {
    server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "deleting"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(404)
            .json_body(serde_json::json!({"type": "not_found", "message": "gone"}));
    });
    server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1")
            .query_param("with_additional_resources", "true");
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "deleting"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1");
        then.status(404)
            .json_body(serde_json::json!({"type": "not_found", "message": "gone"}));
    });
    server.mock(|when, then| {
        when.method(DELETE)
            .path("/vpc/v2/regions/fr-par/private-networks/pn-1");
        then.status(204);
    });
}

fn mock_ready(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1");
        then.status(200).json_body(
            serde_json::json!({"id": "cl-1", "status": "ready", "type": "kapsule-dedicated-4"}),
        );
    });
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "ready"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/kubeconfig")
            .query_param("dl", "1");
        then.status(200).body(KUBECONFIG);
    });
}

#[tokio::test]
async fn provision_records_every_resource_then_bootstraps() {
    let server = mock_server().await;
    mock_creation(&server);
    mock_pool_creation(&server);
    mock_ready(&server);
    let harness = harness(&server, None);

    let cluster = harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect("provision");

    let client_id = format!("herald-{}", harness.data_plane_id);
    assert_eq!(
        cluster.herald,
        HeraldBinding {
            subject: format!("sa-{client_id}"),
            client_id,
        }
    );
    assert_eq!(cluster.capacity.cpu_millis(), 8000);
    assert_eq!(cluster.capacity.memory_mib(), 32768);
    let recorded: Vec<_> = harness.inventory.all();
    assert_eq!(
        recorded,
        vec![
            (resource(ResourceKind::PrivateNetwork, "pn-1"), false),
            (resource(ResourceKind::Cluster, "cl-1"), false),
            (resource(ResourceKind::NodePool, "pool-1"), false),
        ]
    );
    let calls = harness.bootstrapper.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, harness.data_plane_id);
    assert_eq!(calls[0].1, KUBECONFIG);
    assert_eq!(calls[0].2, 3);
    assert_eq!(
        harness.bootstrapper.targets(),
        vec![BootstrapTarget::Customer]
    );
}

#[tokio::test]
async fn quota_failure_is_a_readable_reason_and_rolls_back() {
    let server = mock_server().await;
    mock_servers(&server);
    server.mock(|when, then| {
        when.method(POST)
            .path("/vpc/v2/regions/fr-par/private-networks");
        then.status(200)
            .json_body(serde_json::json!({"id": "pn-1"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/versions");
        then.status(200)
            .json_body(serde_json::json!({"versions": [{"name": "1.31.4"}]}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/k8s/v1/regions/fr-par/clusters");
        then.status(403).json_body(
            serde_json::json!({"type": "quotas_exceeded", "message": "quota for clusters reached"}),
        );
    });
    let delete_network = server.mock(|when, then| {
        when.method(DELETE)
            .path("/vpc/v2/regions/fr-par/private-networks/pn-1");
        then.status(204);
    });
    let harness = harness(&server, None);

    let error = harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect_err("quota");

    assert!(matches!(
        error,
        CoreError::Provision(ProvisionError::QuotaExceeded)
    ));
    assert_eq!(
        error.to_string(),
        "the provider quota in this account does not allow this cluster"
    );
    delete_network.assert_hits_async(1).await;
    assert_eq!(
        harness.inventory.all(),
        vec![(resource(ResourceKind::PrivateNetwork, "pn-1"), true)]
    );
    assert!(harness.bootstrapper.calls().is_empty());
}

#[tokio::test]
async fn inventory_records_use_the_supplied_data_plane_id() {
    let server = mock_server().await;
    mock_creation(&server);
    mock_pool_creation(&server);
    mock_ready(&server);
    let harness = harness(&server, None);

    harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect("provision");

    let ids = harness.inventory.data_plane_ids();
    assert_eq!(ids.len(), 3);
    assert!(ids.iter().all(|id| *id == harness.data_plane_id));
}

static POOL_DELETED: AtomicBool = AtomicBool::new(false);
static CLUSTER_DELETED: AtomicBool = AtomicBool::new(false);

fn pool_delete_seen(request: &HttpMockRequest) -> bool {
    let hit = request.method == "DELETE" && request.path == "/k8s/v1/regions/fr-par/pools/pool-1";
    if hit {
        POOL_DELETED.store(true, Ordering::SeqCst);
    }
    hit
}

fn cluster_delete_seen(request: &HttpMockRequest) -> bool {
    let hit = request.method == "DELETE" && request.path == "/k8s/v1/regions/fr-par/clusters/cl-1";
    if hit {
        CLUSTER_DELETED.store(true, Ordering::SeqCst);
    }
    hit
}

fn pool_alive(_: &HttpMockRequest) -> bool {
    !POOL_DELETED.load(Ordering::SeqCst)
}

fn pool_dead(_: &HttpMockRequest) -> bool {
    POOL_DELETED.load(Ordering::SeqCst)
}

fn cluster_alive(_: &HttpMockRequest) -> bool {
    !CLUSTER_DELETED.load(Ordering::SeqCst)
}

fn cluster_dead(_: &HttpMockRequest) -> bool {
    CLUSTER_DELETED.load(Ordering::SeqCst)
}

#[tokio::test]
async fn pool_that_never_converges_is_reported_and_rolled_back() {
    let server = mock_server().await;
    mock_creation(&server);
    mock_pool_creation(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1")
            .matches(cluster_alive);
        then.status(200).json_body(
            serde_json::json!({"id": "cl-1", "status": "ready", "type": "kapsule-dedicated-4"}),
        );
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1")
            .matches(cluster_dead);
        then.status(404)
            .json_body(serde_json::json!({"type": "not_found", "message": "gone"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-1")
            .matches(pool_alive);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "scaling"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-1")
            .matches(pool_dead);
        then.status(404)
            .json_body(serde_json::json!({"type": "not_found", "message": "gone"}));
    });
    let delete_pool = server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/pools/pool-1")
            .matches(pool_delete_seen);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "deleting"}));
    });
    let delete_cluster = server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1")
            .matches(cluster_delete_seen);
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "deleting"}));
    });
    let delete_network = server.mock(|when, then| {
        when.method(DELETE)
            .path("/vpc/v2/regions/fr-par/private-networks/pn-1");
        then.status(204);
    });
    let harness = harness(&server, None);

    let error = harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect_err("never converges");

    assert!(matches!(
        error,
        CoreError::Provision(ProvisionError::NodePoolNeverConverged)
    ));
    delete_pool.assert_hits_async(1).await;
    delete_cluster.assert_hits_async(1).await;
    delete_network.assert_hits_async(1).await;
    assert!(
        harness
            .inventory
            .all()
            .iter()
            .all(|(_, released)| *released)
    );
    assert_eq!(harness.inventory.recorded(), 3);
    assert!(harness.bootstrapper.calls().is_empty());
}

#[tokio::test]
async fn failure_creating_the_second_resource_leaves_a_consistent_inventory() {
    let server = mock_server().await;
    mock_servers(&server);
    server.mock(|when, then| {
        when.method(POST)
            .path("/vpc/v2/regions/fr-par/private-networks");
        then.status(200)
            .json_body(serde_json::json!({"id": "pn-1"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/versions");
        then.status(200)
            .json_body(serde_json::json!({"versions": [{"name": "1.31.4"}]}));
    });
    let create_cluster = server.mock(|when, then| {
        when.method(POST).path("/k8s/v1/regions/fr-par/clusters");
        then.status(500)
            .json_body(serde_json::json!({"message": "internal"}));
    });
    let create_pool = server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let delete_cluster = server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1"}));
    });
    let delete_network = server.mock(|when, then| {
        when.method(DELETE)
            .path("/vpc/v2/regions/fr-par/private-networks/pn-1");
        then.status(204);
    });
    let harness = harness(&server, None);

    let error = harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect_err("cluster creation fails");

    assert!(
        matches!(error, CoreError::Provision(ProvisionError::Provider(ref reason)) if reason.contains("500"))
    );
    create_cluster.assert_hits_async(1).await;
    create_pool.assert_hits_async(0).await;
    delete_cluster.assert_hits_async(0).await;
    delete_network.assert_hits_async(1).await;
    assert_eq!(
        harness.inventory.all(),
        vec![(resource(ResourceKind::PrivateNetwork, "pn-1"), true)]
    );
}

#[tokio::test]
async fn deprovision_removes_the_recorded_resources_and_a_second_call_removes_nothing() {
    let server = mock_server().await;
    let delete_pool = server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "deleting"}));
    });
    let delete_cluster = server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "deleting"}));
    });
    let delete_network = server.mock(|when, then| {
        when.method(DELETE)
            .path("/vpc/v2/regions/fr-par/private-networks/pn-1");
        then.status(204);
    });
    server.mock(|when, then| {
        when.method(GET);
        then.status(404)
            .json_body(serde_json::json!({"type": "not_found", "message": "gone"}));
    });
    let id = DataPlaneId(Uuid::new_v4());
    let harness = harness(
        &server,
        Some(customer_data_plane(id, CloudCredentialId(Uuid::new_v4()))),
    );
    harness
        .inventory
        .seed(id, resource(ResourceKind::PrivateNetwork, "pn-1"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::Cluster, "cl-1"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-1"));

    harness.provisioner.deprovision(&id).await.expect("first");
    delete_pool.assert_hits_async(1).await;
    delete_cluster.assert_hits_async(1).await;
    delete_network.assert_hits_async(1).await;

    harness.provisioner.deprovision(&id).await.expect("second");
    delete_pool.assert_hits_async(1).await;
    delete_cluster.assert_hits_async(1).await;
    delete_network.assert_hits_async(1).await;
    assert!(
        harness
            .inventory
            .all()
            .iter()
            .all(|(_, released)| *released)
    );
}

#[tokio::test]
async fn teardown_after_a_crash_deletes_exactly_what_was_recorded() {
    let server = mock_server().await;
    mock_deletions(&server);
    let delete_pool = server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/pools/never-created");
        then.status(200).json_body(serde_json::json!({"id": "x"}));
    });
    let id = DataPlaneId(Uuid::new_v4());
    let harness = harness(
        &server,
        Some(customer_data_plane(id, CloudCredentialId(Uuid::new_v4()))),
    );
    harness
        .inventory
        .seed(id, resource(ResourceKind::PrivateNetwork, "pn-1"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::Cluster, "cl-1"));

    harness
        .provisioner
        .deprovision(&id)
        .await
        .expect("teardown");

    delete_pool.assert_hits_async(0).await;
    assert_eq!(
        harness.inventory.all(),
        vec![
            (resource(ResourceKind::PrivateNetwork, "pn-1"), true),
            (resource(ResourceKind::Cluster, "cl-1"), true),
        ]
    );
}

thread_local! {
    static LOGS: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

struct ThreadLogs;

impl io::Write for ThreadLogs {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        LOGS.with_borrow_mut(|logs| logs.extend_from_slice(buf));
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One subscriber for the whole test binary, because a scoped one misses events when other
/// tests register the same callsites at the same time. It writes to the thread the event
/// happened on, and a `#[tokio::test]` runs everything it does on its own.
fn capture() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_writer(|| ThreadLogs)
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .finish();
        tracing::subscriber::set_global_default(subscriber).ok();
    });
}

#[tokio::test]
async fn no_secret_reaches_a_log_line_or_an_error() {
    capture();
    // `--test-threads=1` runs every test on the same thread.
    LOGS.take();

    let ok_server = mock_server().await;
    mock_creation(&ok_server);
    mock_pool_creation(&ok_server);
    mock_ready(&ok_server);
    let ok = harness(&ok_server, None);
    ok.provisioner
        .provision(ok.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect("provision");

    let failing_server = mock_server().await;
    mock_servers(&failing_server);
    failing_server.mock(|when, then| {
        when.method(POST)
            .path("/vpc/v2/regions/fr-par/private-networks");
        then.status(403)
            .json_body(serde_json::json!({"type": "denied_authentication", "message": "denied"}));
    });
    let failing = harness(&failing_server, None);
    let error = failing
        .provisioner
        .provision(failing.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect_err("denied");
    assert!(matches!(
        error,
        CoreError::Provision(ProvisionError::CredentialRejected)
    ));

    let malformed = ScalewayVerifier::new(&config(&failing_server))
        .expect("verifier")
        .verify(
            Provider::Scaleway,
            &SecretString::new(format!("{{\"secret_key\":\"{SECRET_KEY}\"")),
        )
        .await
        .expect_err("malformed");

    let logs = String::from_utf8(LOGS.take()).expect("utf8");
    assert_eq!(
        logs.matches("private network created").count(),
        1,
        "only what this test does is captured"
    );
    for forbidden in [SECRET_KEY, "SCWACCESSKEY", "KUBECONFIGTOKEN"] {
        assert!(!logs.contains(forbidden), "log leaks {forbidden}");
        assert!(!format!("{error} {error:?}").contains(forbidden));
        assert!(!format!("{malformed} {malformed:?}").contains(forbidden));
    }
}

fn mock_resize_state(server: &MockServer, pool_node_type: &str, cluster_type: &str) {
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(200).json_body(serde_json::json!({
            "id": "pool-1", "status": "ready", "node_type": pool_node_type, "size": 3
        }));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "ready", "type": cluster_type}));
    });
}

fn resize_harness(server: &MockServer) -> (Harness, DataPlaneId) {
    let id = DataPlaneId(Uuid::new_v4());
    let harness = harness(
        server,
        Some(customer_data_plane(id, CloudCredentialId(Uuid::new_v4()))),
    );
    harness
        .inventory
        .seed(id, resource(ResourceKind::Cluster, "cl-1"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-1"));
    (harness, id)
}

#[tokio::test]
async fn resize_updates_the_pool_bounds_and_the_control_plane() {
    let server = mock_server().await;
    mock_resize_state(&server, "PRO2-S", "kapsule");
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/available-types");
        then.status(200)
            .json_body(serde_json::json!({"cluster_types": [{"name": "kapsule-dedicated-4"}]}));
    });
    let patch = server.mock(|when, then| {
        when.method(PATCH)
            .path("/k8s/v1/regions/fr-par/pools/pool-1")
            .json_body_partial(r#"{"autoscaling":true,"min_size":2,"max_size":4,"size":3}"#);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let set_type = server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/set-type")
            .json_body_partial(r#"{"type":"kapsule-dedicated-4"}"#);
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1"}));
    });
    let (harness, id) = resize_harness(&server);

    harness
        .provisioner
        .resize(&id, &profile("kapsule-dedicated-4", "PRO2-S"))
        .await
        .expect("resize");

    patch.assert_hits_async(1).await;
    set_type.assert_hits_async(1).await;
}

#[tokio::test]
async fn resize_refuses_a_node_type_change_without_touching_anything() {
    let server = mock_server().await;
    mock_resize_state(&server, "PRO2-M", "kapsule-dedicated-4");
    let patch = server.mock(|when, then| {
        when.method(PATCH);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let (harness, id) = resize_harness(&server);

    let error = harness
        .provisioner
        .resize(&id, &profile("kapsule-dedicated-4", "PRO2-S"))
        .await
        .expect_err("refused");

    assert!(error.to_string().contains("cannot change the node type"));
    patch.assert_hits_async(0).await;
}

#[tokio::test]
async fn resize_refuses_a_control_plane_the_cluster_cannot_reach() {
    let server = mock_server().await;
    mock_resize_state(&server, "PRO2-S", "kapsule");
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/available-types");
        then.status(200)
            .json_body(serde_json::json!({"cluster_types": []}));
    });
    let patch = server.mock(|when, then| {
        when.method(PATCH);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let (harness, id) = resize_harness(&server);

    let error = harness
        .provisioner
        .resize(&id, &profile("kapsule-dedicated-4", "PRO2-S"))
        .await
        .expect_err("refused");

    assert!(error.to_string().contains("cannot move this cluster"));
    patch.assert_hits_async(0).await;
}

fn catalog(server: &MockServer) -> ScalewayCatalog<FakeStore> {
    ScalewayCatalog::new(
        config(server),
        FakeStore {
            secret: secret_json(),
        },
    )
    .expect("catalog")
}

#[tokio::test]
async fn catalog_maps_cluster_types_and_instance_prices() {
    let server = mock_server().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/cluster-types")
            .header("x-auth-token", SECRET_KEY);
        then.status(200).json_body(serde_json::json!({
            "cluster_types": [
                {"name": "kapsule", "availability": "available", "dedicated": false},
                {"name": "kapsule-dedicated-4", "availability": "available", "dedicated": true},
                {"name": "kapsule-dedicated-8", "availability": "shortage", "dedicated": true},
                {"name": "kapsule-dedicated-16", "availability": "available", "dedicated": true}
            ]
        }));
    });
    mock_servers(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path("/product-catalog/v2alpha1/public-catalog/products")
            .query_param("product_types", "kubernetes")
            .query_param("region", "fr-par");
        then.status(200).json_body(serde_json::json!({
            "products": [{
                "variant": "kapsule-dedicated-4",
                "price": {"retail_price": {"currency_code": "EUR", "units": 0, "nanos": 150000000}},
                "unit_of_measure": {"unit": "hour", "size": 1},
                "properties": {"kubernetes": {"kapsule_control_plane": {}}}
            }]
        }));
    });
    let catalog = catalog(&server);

    let offers = catalog
        .offers(
            Provider::Scaleway,
            &CloudCredentialId(Uuid::new_v4()),
            &Region::new("fr-par"),
        )
        .await
        .expect("offers");

    assert_eq!(
        offers.control_planes,
        vec![
            ControlPlaneOffer {
                id: ControlPlaneOfferId::new("kapsule"),
                kind: ControlPlaneKind::Mutualized,
                monthly_price: Money::ZERO,
            },
            ControlPlaneOffer {
                id: ControlPlaneOfferId::new("kapsule-dedicated-4"),
                kind: ControlPlaneKind::Dedicated,
                monthly_price: Money::new(10_800),
            },
        ]
    );
    assert_eq!(
        offers.node_types,
        vec![
            NodeOffer {
                node_type: NodeType::new("PRO2-M"),
                monthly_price: Money::new(14_400),
            },
            NodeOffer {
                node_type: NodeType::new("PRO2-S"),
                monthly_price: Money::new(7_200),
            },
        ]
    );
}

#[tokio::test]
async fn catalog_maps_a_rejected_key_and_an_unknown_region() {
    let server = mock_server().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/cluster-types");
        then.status(401)
            .json_body(serde_json::json!({"type": "denied_authentication", "message": "bad key"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/mars-1/cluster-types");
        then.status(400).json_body(
            serde_json::json!({"type": "invalid_arguments", "message": "region is invalid"}),
        );
    });
    let catalog = catalog(&server);
    let credential = CloudCredentialId(Uuid::new_v4());

    let rejected = catalog
        .offers(Provider::Scaleway, &credential, &Region::new("fr-par"))
        .await
        .expect_err("rejected");
    let unknown = catalog
        .offers(Provider::Scaleway, &credential, &Region::new("mars-1"))
        .await
        .expect_err("unknown region");

    assert!(matches!(rejected, CatalogError::CredentialRejected));
    assert!(matches!(
        unknown,
        CatalogError::RegionUnavailable { region } if region == "mars-1"
    ));
}

fn mock_iam(server: &MockServer, permission_sets: &[&str]) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/api-keys/SCWVERIFIEDKEY")
            .header("x-auth-token", SECRET_KEY);
        then.status(200)
            .json_body(serde_json::json!({"application_id": "app-1"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/account/v3/projects/proj-1");
        then.status(200)
            .json_body(serde_json::json!({"organization_id": "org-1"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/policies")
            .query_param("organization_id", "org-1")
            .query_param("application_ids", "app-1");
        then.status(200)
            .json_body(serde_json::json!({"policies": [{"id": "pol-1"}]}));
    });
    let names: Vec<String> = permission_sets
        .iter()
        .map(|name| name.to_string())
        .collect();
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/rules")
            .query_param("policy_id", "pol-1");
        then.status(200).json_body(serde_json::json!({
            "rules": [{"permission_set_names": names}]
        }));
    });
}

const MINIMAL: [&str; 5] = [
    "KubernetesFullAccess",
    "InstancesReadOnly",
    "PrivateNetworksFullAccess",
    "ProjectReadOnly",
    "IAMReadOnly",
];

async fn verify(server: &MockServer) -> Result<(), CredentialError> {
    ScalewayVerifier::new(&config(server))
        .expect("verifier")
        .verify(Provider::Scaleway, &SecretString::new(verified_json()))
        .await
        .map(|_| ())
}

#[tokio::test]
async fn verifier_accepts_the_minimal_permission_sets() {
    let server = mock_server().await;
    mock_iam(&server, &MINIMAL);

    verify(&server).await.expect("accepted");
}

async fn verified(server: &MockServer) -> Result<ScopeCheck, CredentialError> {
    ScalewayVerifier::new(&config(server))
        .expect("verifier")
        .verify(Provider::Scaleway, &SecretString::new(verified_json()))
        .await
}

fn mock_application(server: &MockServer, name: &str) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/applications/app-1")
            .header("x-auth-token", SECRET_KEY);
        then.status(200)
            .json_body(serde_json::json!({"id": "app-1", "name": name}));
    });
}

#[tokio::test]
async fn verifier_names_the_application_its_key_belongs_to() {
    let server = mock_server().await;
    mock_iam(&server, &MINIMAL);
    mock_application(&server, "autharie");

    let check = verified(&server).await.expect("accepted");

    assert_eq!(check.application_name.as_deref(), Some("autharie"));
}

#[tokio::test]
async fn verifier_trims_the_name_of_the_application() {
    let server = mock_server().await;
    mock_iam(&server, &MINIMAL);
    mock_application(&server, "  autharie  ");

    let check = verified(&server).await.expect("accepted");

    assert_eq!(check.application_name.as_deref(), Some("autharie"));
}

#[tokio::test]
async fn verifier_gives_no_name_to_an_application_without_one() {
    let server = mock_server().await;
    mock_iam(&server, &MINIMAL);
    mock_application(&server, "   ");

    let check = verified(&server).await.expect("accepted");

    assert_eq!(check.application_name, None);
}

#[tokio::test]
async fn verifier_accepts_a_key_whose_application_cannot_be_read() {
    let server = mock_server().await;
    mock_iam(&server, &MINIMAL);
    server.mock(|when, then| {
        when.method(GET).path("/iam/v1alpha1/applications/app-1");
        then.status(403).json_body(
            serde_json::json!({"type": "permissions_denied", "message": "no application access"}),
        );
    });

    let check = verified(&server).await.expect("accepted");

    assert_eq!(check.application_name, None);
}

#[tokio::test]
async fn verifier_gives_no_name_to_a_key_that_belongs_to_a_person() {
    let server = mock_server().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/api-keys/SCWVERIFIEDKEY");
        then.status(200)
            .json_body(serde_json::json!({"user_id": "user-1"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/account/v3/projects/proj-1");
        then.status(200)
            .json_body(serde_json::json!({"organization_id": "org-1"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/policies")
            .query_param("user_ids", "user-1");
        then.status(200)
            .json_body(serde_json::json!({"policies": [{"id": "pol-1"}]}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/rules")
            .query_param("policy_id", "pol-1");
        then.status(200)
            .json_body(serde_json::json!({"rules": [{"permission_set_names": MINIMAL}]}));
    });
    let person = server.mock(|when, then| {
        when.method(GET).path("/iam/v1alpha1/users/user-1");
        then.status(200)
            .json_body(serde_json::json!({"email": "me@example.test"}));
    });

    let check = verified(&server).await.expect("accepted");

    assert_eq!(check.application_name, None);
    assert_eq!(person.hits(), 0);
}

async fn verify_with_organization(
    server: &MockServer,
    organization_id: &str,
) -> Result<(), CredentialError> {
    let secret = format!(
        r#"{{"access_key":"SCWVERIFIEDKEY","secret_key":"{SECRET_KEY}","project_id":"proj-1","organization_id":"{organization_id}"}}"#
    );
    ScalewayVerifier::new(&config(server))
        .expect("verifier")
        .verify(Provider::Scaleway, &SecretString::new(secret))
        .await
        .map(|_| ())
}

#[tokio::test]
async fn verifier_accepts_the_organization_of_the_project() {
    let server = mock_server().await;
    mock_iam(&server, &MINIMAL);

    verify_with_organization(&server, "org-1")
        .await
        .expect("accepted");
}

#[tokio::test]
async fn verifier_refuses_an_organization_the_project_does_not_belong_to() {
    let server = mock_server().await;
    mock_iam(&server, &MINIMAL);

    let error = verify_with_organization(&server, "org-other")
        .await
        .expect_err("refused");

    assert!(matches!(error, CredentialError::Invalid));
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("org-other"));
    assert!(!shown.contains("org-1"));
    assert!(!shown.contains(SECRET_KEY));
}

#[tokio::test]
async fn verifier_without_an_organization_behaves_as_before() {
    let server = mock_server().await;
    mock_iam(&server, &MINIMAL);

    verify(&server).await.expect("accepted");
}

#[tokio::test]
async fn verifier_lists_what_is_missing() {
    let server = mock_server().await;
    mock_iam(&server, &["KubernetesFullAccess", "IAMReadOnly"]);

    let error = verify(&server).await.expect_err("missing");

    assert!(matches!(
        error,
        CredentialError::MissingPermissions { missing }
            if missing == ["InstancesReadOnly", "PrivateNetworksFullAccess", "ProjectReadOnly"]
    ));
}

#[tokio::test]
async fn verifier_lists_what_is_excess() {
    let server = mock_server().await;
    let mut granted = MINIMAL.to_vec();
    granted.push("AllProductsFullAccess");
    mock_iam(&server, &granted);

    let error = verify(&server).await.expect_err("excess");

    assert!(matches!(
        error,
        CredentialError::ExcessPermissions { extra } if extra == ["AllProductsFullAccess"]
    ));
}

#[tokio::test]
async fn verifier_rejects_an_unauthenticated_key_and_a_malformed_payload() {
    let server = mock_server().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/api-keys/SCWVERIFIEDKEY");
        then.status(401)
            .json_body(serde_json::json!({"type": "denied_authentication", "message": "bad key"}));
    });

    assert!(matches!(
        verify(&server).await,
        Err(CredentialError::Invalid)
    ));
    let malformed = ScalewayVerifier::new(&config(&server))
        .expect("verifier")
        .verify(Provider::Scaleway, &SecretString::new("not json"))
        .await;
    assert!(matches!(malformed, Err(CredentialError::Invalid)));
}

#[tokio::test]
async fn verifier_asks_for_iam_read_when_the_key_cannot_be_inspected() {
    let server = mock_server().await;
    server.mock(|when, then| {
        when.method(GET)
            .path("/iam/v1alpha1/api-keys/SCWVERIFIEDKEY");
        then.status(403).json_body(
            serde_json::json!({"type": "permissions_denied", "message": "no iam access"}),
        );
    });

    assert!(matches!(
        verify(&server).await,
        Err(CredentialError::MissingPermissions { missing }) if missing == ["IAMReadOnly"]
    ));
}

const PLATFORM_KEY: &str = "PLATFORMKEYVALUE-91c2";
const ZONE: &str = "/vpc-gw/v2/zones/fr-par-1";

fn platform_config(server: &MockServer, gateway_type: Option<&str>) -> ScalewayConfig {
    let mut platform = PlatformClusters::new(PlatformAccount {
        secret_key: SecretString::new(PLATFORM_KEY),
        project_id: "proj-platform".to_string(),
    });
    platform.gateway_type = gateway_type.map(str::to_string);
    ScalewayConfig {
        platform: Some(platform),
        ..config(server)
    }
}

fn platform_harness(
    server: &MockServer,
    data_plane: Option<DataPlane>,
    gateway_type: Option<&str>,
) -> Harness {
    harness_with(data_plane, platform_config(server, gateway_type))
}

impl Harness {
    fn platform_request(&self, blueprint: ClusterBlueprint) -> ProvisionRequest {
        let shape = match blueprint {
            ClusterBlueprint::Launch => a_shape(3, 10, 500),
            ClusterBlueprint::Starter => a_shape(2, 2, 40),
            ClusterBlueprint::Dev => a_shape(1, 1, 20),
        };
        self.platform_request_shaped(blueprint, shape)
    }

    fn platform_request_shaped(
        &self,
        blueprint: ClusterBlueprint,
        shape: ClusterShape,
    ) -> ProvisionRequest {
        ProvisionRequest {
            data_plane_id: self.data_plane_id,
            owner: None,
            region: Region::new("fr-par"),
            minimum: DeploymentResources::DEFAULT,
            target: ProvisionTarget::Platform {
                provider: Provider::Scaleway,
                blueprint,
                shape,
            },
        }
    }
}

fn a_shape(min_nodes: u32, max_nodes: u32, volume_gib: u32) -> ClusterShape {
    ClusterShape::new("DEV1-M", min_nodes, max_nodes, volume_gib).expect("a shape")
}

fn exclusive_data_plane(id: DataPlaneId) -> DataPlane {
    let mut data_plane = DataPlane::new(
        DataPlaneAllocation::Exclusive {
            organisation_id: OrganisationId(Uuid::new_v4()),
            deployment_id: DeploymentId(Uuid::new_v4()),
        },
        Region::new("fr-par"),
        Capacity::new(1000, 1024, 1).expect("capacity"),
    );
    data_plane.id = id;
    data_plane
}

fn launch_data_plane(id: DataPlaneId) -> DataPlane {
    let mut data_plane = DataPlane::to_build(
        DataPlaneAllocation::Shared,
        Region::new("fr-par"),
        Capacity::new(1000, 1024, 1).expect("capacity"),
        ClusterBlueprint::Launch,
        a_shape(3, 10, 500),
    );
    data_plane.id = id;
    data_plane
}

fn not_found() -> serde_json::Value {
    serde_json::json!({"type": "not_found", "message": "gone"})
}

fn mock_platform_catalog(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/instance/v1/zones/fr-par-1/products/servers")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200).json_body(serde_json::json!({
            "servers": {"DEV1-M": {"hourly_price": 0.02, "ncpus": 3, "ram": 4 * GIB}}
        }));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/cluster-types")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200).json_body(serde_json::json!({
            "cluster_types": [
                {"name": "kapsule-dedicated-4", "availability": "available", "dedicated": true},
                {"name": "kapsule", "availability": "available", "dedicated": false}
            ]
        }));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/versions")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200)
            .json_body(serde_json::json!({"versions": [{"name": "1.31.4"}]}));
    });
}

fn mock_gateway_types(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("{ZONE}/gateway-types"))
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200).json_body(serde_json::json!({
            "types": [
                {"name": "VPC-GW-L", "bandwidth": 1_000_000_000u64, "zone": "fr-par-1"},
                {"name": "VPC-GW-S", "bandwidth": 100_000_000u64, "zone": "fr-par-1"},
                {"name": "VPC-GW-M", "bandwidth": 500_000_000u64, "zone": "fr-par-1"}
            ]
        }));
    })
}

struct PlatformMocks<'a> {
    network: httpmock::Mock<'a>,
    ip: httpmock::Mock<'a>,
    gateway: httpmock::Mock<'a>,
    gateway_network: httpmock::Mock<'a>,
    cluster: httpmock::Mock<'a>,
}

fn mock_platform_creation<'a>(
    server: &'a MockServer,
    gateway_type: &str,
    address: &str,
) -> PlatformMocks<'a> {
    let network = server.mock(|when, then| {
        when.method(POST)
            .path("/vpc/v2/regions/fr-par/private-networks")
            .header("x-auth-token", PLATFORM_KEY)
            .json_body_partial(r#"{"project_id":"proj-platform"}"#);
        then.status(200)
            .json_body(serde_json::json!({"id": "pn-1"}));
    });
    let ip = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{ZONE}/ips"))
            .header("x-auth-token", PLATFORM_KEY)
            .json_body_partial(r#"{"project_id":"proj-platform"}"#);
        then.status(200)
            .json_body(serde_json::json!({"id": "ip-1", "address": address}));
    });
    let gateway = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{ZONE}/gateways"))
            .header("x-auth-token", PLATFORM_KEY)
            .json_body_partial(format!(
                r#"{{"project_id":"proj-platform","type":"{gateway_type}","ip_id":"ip-1","enable_smtp":false,"enable_bastion":false}}"#
            ));
        then.status(200)
            .json_body(serde_json::json!({"id": "gw-1", "status": "allocating"}));
    });
    let gateway_network = server.mock(|when, then| {
        when.method(POST)
            .path(format!("{ZONE}/gateway-networks"))
            .header("x-auth-token", PLATFORM_KEY)
            .json_body_partial(
                r#"{"gateway_id":"gw-1","private_network_id":"pn-1","enable_masquerade":true,"push_default_route":true}"#,
            );
        then.status(200)
            .json_body(serde_json::json!({"id": "gn-1", "status": "created"}));
    });
    let cluster = server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters")
            .header("x-auth-token", PLATFORM_KEY)
            .json_body_partial(
                r#"{"version":"1.31.4","type":"kapsule","private_network_id":"pn-1","project_id":"proj-platform"}"#,
            );
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "creating", "type": "kapsule"}));
    });
    PlatformMocks {
        network,
        ip,
        gateway,
        gateway_network,
        cluster,
    }
}

static DELETIONS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

const LISTINGS: [(&str, &str); 6] = [
    (
        "/vpc/v2/regions/fr-par/private-networks",
        "private_networks",
    ),
    ("/vpc-gw/v2/zones/fr-par-1/ips", "ips"),
    ("/vpc-gw/v2/zones/fr-par-1/gateways", "gateways"),
    (
        "/vpc-gw/v2/zones/fr-par-1/gateway-networks",
        "gateway_networks",
    ),
    (
        "/instance/v1/zones/fr-par-1/security_groups",
        "security_groups",
    ),
    ("/k8s/v1/regions/fr-par/clusters", "clusters"),
];

/// A server whose account holds no resource yet.
async fn mock_server() -> MockServer {
    let server = account_server().await;
    mock_empty_listings(&server, &[]);
    server
}

fn mock_empty_listings(server: &MockServer, except: &[&str]) {
    for (path, key) in LISTINGS {
        if !except.contains(&key) {
            mock_listing(server, path, key, serde_json::json!([]));
        }
    }
    server.mock(|when, then| {
        when.method(GET)
            .path("/instance/v1/zones/fr-par-1/security_groups/sg-1/rules");
        then.status(200).json_body(serde_json::json!({"rules": []}));
    });
    if !except.contains(&"pools") {
        mock_listing(
            server,
            "/k8s/v1/regions/fr-par/clusters/cl-1/pools",
            "pools",
            serde_json::json!([]),
        );
    }
}

fn mock_listing<'a>(
    server: &'a MockServer,
    path: &str,
    key: &str,
    items: serde_json::Value,
) -> httpmock::Mock<'a> {
    server.mock(|when, then| {
        when.method(GET).path(path);
        then.status(200)
            .json_body(serde_json::json!({ key: items }));
    })
}

async fn account_server() -> MockServer {
    let server = MockServer::start_async().await;
    let port = format!(":{}", server.address().port());
    DELETIONS
        .lock()
        .expect("deletions lock")
        .retain(|(host, _)| !host.ends_with(&port));
    server
}

fn host_of(request: &HttpMockRequest) -> String {
    request
        .headers
        .iter()
        .flatten()
        .find(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

fn record_deletion(request: &HttpMockRequest) -> bool {
    if request.method == "DELETE" {
        DELETIONS
            .lock()
            .expect("deletions lock")
            .push((host_of(request), request.path.clone()));
    }
    false
}

fn already_deleted(request: &HttpMockRequest) -> bool {
    let host = host_of(request);
    DELETIONS
        .lock()
        .expect("deletions lock")
        .iter()
        .any(|(seen_host, path)| *seen_host == host && *path == request.path)
}

fn not_deleted_yet(request: &HttpMockRequest) -> bool {
    !already_deleted(request)
}

fn mock_gateway_states(server: &MockServer, gateway: &str, gateway_network: &str) {
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("{ZONE}/gateways/gw-1"))
            .matches(not_deleted_yet);
        then.status(200)
            .json_body(serde_json::json!({"id": "gw-1", "status": gateway}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("{ZONE}/gateway-networks/gn-1"))
            .matches(not_deleted_yet);
        then.status(200)
            .json_body(serde_json::json!({"id": "gn-1", "status": gateway_network}));
    });
}

fn mock_platform_pool<'a>(server: &'a MockServer, partial: &str) -> httpmock::Mock<'a> {
    server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools")
            .header("x-auth-token", PLATFORM_KEY)
            .json_body_partial(partial);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "scaling"}));
    })
}

fn mock_gateway_deletions(server: &MockServer) -> [httpmock::Mock<'_>; 3] {
    server.mock(|when, then| {
        when.method(DELETE).matches(record_deletion);
        then.status(500);
    });
    let gateway_network = server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("{ZONE}/gateway-networks/gn-1"))
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200)
            .json_body(serde_json::json!({"id": "gn-1", "status": "detaching"}));
    });
    let gateway = server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("{ZONE}/gateways/gw-1"))
            .query_param("delete_ip", "false")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200)
            .json_body(serde_json::json!({"id": "gw-1", "status": "deleting"}));
    });
    let ip = server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("{ZONE}/ips/ip-1"))
            .header("x-auth-token", PLATFORM_KEY);
        then.status(204);
    });
    [gateway_network, gateway, ip]
}

fn mock_gone_after_delete(server: &MockServer) {
    for path in [
        format!("{ZONE}/gateway-networks/gn-1"),
        format!("{ZONE}/gateways/gw-1"),
        "/k8s/v1/regions/fr-par/pools/pool-1".to_string(),
        "/k8s/v1/regions/fr-par/clusters/cl-1".to_string(),
    ] {
        server.mock(|when, then| {
            when.method(GET).path(path).matches(already_deleted);
            then.status(404).json_body(not_found());
        });
    }
}

fn mock_platform_deletions(server: &MockServer) -> [httpmock::Mock<'_>; 6] {
    let [gateway_network, gateway, ip] = mock_gateway_deletions(server);
    let pool = server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "deleting"}));
    });
    let cluster = server.mock(|when, then| {
        when.method(DELETE)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1")
            .query_param("with_additional_resources", "true");
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "deleting"}));
    });
    let network = server.mock(|when, then| {
        when.method(DELETE)
            .path("/vpc/v2/regions/fr-par/private-networks/pn-1");
        then.status(204);
    });
    mock_gone_after_delete(server);
    [pool, cluster, gateway_network, gateway, ip, network]
}

fn mock_platform_ready(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "ready", "type": "kapsule"}));
    });
    mock_ready(server);
}

fn no_autoscaling_bounds_and_private_nodes(request: &HttpMockRequest) -> bool {
    let Some(body) = request.body.as_deref() else {
        return false;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    body.get("min_size").is_none()
        && body.get("max_size").is_none()
        && body["autoscaling"] == false
        && body["autohealing"] == true
        && body["public_ip_disabled"] == true
}

fn without_public_ip_disabled(request: &HttpMockRequest) -> bool {
    let Some(body) = request.body.as_deref() else {
        return false;
    };
    serde_json::from_slice::<serde_json::Value>(body)
        .map(|body| body.get("public_ip_disabled").is_none())
        .unwrap_or(false)
}

fn platform_resources() -> Vec<ProvisionedResource> {
    vec![
        resource(ResourceKind::PrivateNetwork, "pn-1"),
        resource(ResourceKind::GatewayIp, "ip-1"),
        resource(ResourceKind::PublicGateway, "gw-1"),
        resource(ResourceKind::GatewayNetwork, "gn-1"),
        resource(ResourceKind::Cluster, "cl-1"),
        resource(ResourceKind::NodePool, "pool-1"),
    ]
}

fn teardown_order() -> Vec<ProvisionedResource> {
    vec![
        resource(ResourceKind::NodePool, "pool-1"),
        resource(ResourceKind::Cluster, "cl-1"),
        resource(ResourceKind::GatewayNetwork, "gn-1"),
        resource(ResourceKind::PublicGateway, "gw-1"),
        resource(ResourceKind::GatewayIp, "ip-1"),
        resource(ResourceKind::PrivateNetwork, "pn-1"),
    ]
}

/// @spec-offers-20
#[tokio::test]
async fn a_starter_build_creates_the_network_the_gateway_the_cluster_and_private_nodes() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    let mocks = mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "running", "ready");
    let pool = server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools")
            .header("x-auth-token", PLATFORM_KEY)
            .json_body_partial(
                r#"{"name":"autharie-pool","node_type":"DEV1-M","size":2,"zone":"fr-par-1","public_ip_disabled":true}"#,
            )
            .matches(no_autoscaling_bounds_and_private_nodes);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "scaling"}));
    });
    mock_platform_ready(&server);
    let harness = platform_harness(&server, None, None);

    let cluster = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect("provision");

    assert_eq!(
        cluster.egress_address,
        Some("51.15.0.7".parse().expect("address"))
    );
    assert_eq!(cluster.capacity.cpu_millis(), 6000);
    assert_eq!(cluster.capacity.memory_mib(), 8192);
    assert_eq!(cluster.capacity.storage_gib(), 40);
    for mock in [
        &mocks.network,
        &mocks.ip,
        &mocks.gateway,
        &mocks.gateway_network,
        &mocks.cluster,
        &pool,
    ] {
        mock.assert_hits_async(1).await;
    }
    assert_eq!(
        harness.inventory.all(),
        platform_resources()
            .into_iter()
            .take(5)
            .chain([resource(ResourceKind::NodePool, "pool-1")])
            .map(|resource| (resource, false))
            .collect::<Vec<_>>()
    );
    assert_eq!(harness.bootstrapper.calls().len(), 1);
}

#[tokio::test]
async fn a_launch_build_scales_between_three_and_ten_nodes_and_has_no_owner() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    let mocks = mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "running", "ready");
    let pool = mock_platform_pool(
        &server,
        r#"{"node_type":"DEV1-M","size":3,"autoscaling":true,"min_size":3,"max_size":10,"public_ip_disabled":true,"autohealing":true}"#,
    );
    mock_platform_ready(&server);
    let harness = platform_harness(&server, None, None);

    let cluster = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Launch))
        .await
        .expect("provision");

    pool.assert_hits_async(1).await;
    mocks.cluster.assert_hits_async(1).await;
    assert_eq!(cluster.capacity.cpu_millis(), 30_000);
    assert_eq!(cluster.capacity.memory_mib(), 40_960);
    assert_eq!(cluster.capacity.storage_gib(), 500);
    assert_eq!(harness.bootstrapper.owners(), vec![None]);
    assert_eq!(
        harness.bootstrapper.targets(),
        vec![BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Launch
        }]
    );
}

/// @spec-dparch-7
#[tokio::test]
async fn a_build_the_bootstrapper_refuses_never_reaches_the_provider() {
    let server = mock_server().await;
    let anything = server.mock(|when, then| {
        when.any_request();
        then.status(200);
    });
    let harness = platform_harness(&server, None, None);
    let provisioner = ScalewayProvisioner::new(
        platform_config(&server, None),
        FakeStore {
            secret: secret_json(),
        },
        harness.inventory.clone(),
        FakeRepository { data_plane: None },
        FakeBootstrapper::refusing(harness.inventory.clone()),
    )
    .expect("provisioner");

    let error = provisioner
        .provision(harness.platform_request(ClusterBlueprint::Dev))
        .await
        .unwrap_err();

    assert!(error.to_string().contains("refused"), "{error}");
    anything.assert_hits(0);
}

#[tokio::test]
async fn a_platform_build_follows_the_shape_the_plane_carries() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    let mocks = mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "running", "ready");
    let pool = mock_platform_pool(
        &server,
        r#"{"node_type":"DEV1-M","size":1,"autoscaling":true,"min_size":1,"max_size":2,"public_ip_disabled":true,"autohealing":true}"#,
    );
    mock_platform_ready(&server);
    let harness = platform_harness(&server, None, None);

    let cluster = harness
        .provisioner
        .provision(harness.platform_request_shaped(ClusterBlueprint::Launch, a_shape(1, 2, 50)))
        .await
        .expect("provision");

    pool.assert_hits_async(1).await;
    mocks.cluster.assert_hits_async(1).await;
    assert_eq!(cluster.capacity.cpu_millis(), 6_000);
    assert_eq!(cluster.capacity.storage_gib(), 50);
}

#[tokio::test]
async fn the_platform_catalog_lists_node_types_with_resources_and_a_monthly_price() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    let catalog = ScalewayPlatformCatalog::new(platform_config(&server, None)).expect("a catalog");

    let offers = catalog
        .node_types(&Region::new("fr-par"))
        .await
        .expect("listed");

    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].name, "DEV1-M");
    assert_eq!(offers[0].cpu_millis, 3_000);
    assert_eq!(offers[0].memory_mib, 4_096);
    assert_eq!(offers[0].monthly_price.minor_units(), 1_440);
}

#[tokio::test]
async fn without_platform_clusters_the_catalog_is_unavailable() {
    let server = mock_server().await;
    let catalog = ScalewayPlatformCatalog::new(config(&server)).expect("a catalog");

    let refused = catalog
        .node_types(&Region::new("fr-par"))
        .await
        .expect_err("no platform account");

    assert!(matches!(refused, CoreError::ProvisioningUnavailable { .. }));
}

#[tokio::test]
async fn the_volume_budget_never_goes_below_what_the_first_deployment_needs() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "running", "ready");
    mock_platform_pool(&server, r#"{"size":2}"#);
    mock_platform_ready(&server);
    let harness = platform_harness(&server, None, None);
    let mut request = harness.platform_request(ClusterBlueprint::Starter);
    request.minimum = DeploymentResources::new(500, 1024, 100).expect("resources");

    let cluster = harness
        .provisioner
        .provision(request)
        .await
        .expect("provision");

    assert_eq!(cluster.capacity.storage_gib(), 100);
}

#[tokio::test]
async fn the_pool_waits_for_the_gateway_network_to_be_ready() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "running", "attaching");
    let pool = mock_platform_pool(&server, r#"{"size":2}"#);
    mock_platform_deletions(&server);
    let harness = platform_harness(&server, None, None);

    let error = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect_err("never ready");

    assert!(error.to_string().contains("gateway network"), "{error}");
    pool.assert_hits_async(0).await;
    assert!(
        harness
            .inventory
            .all()
            .iter()
            .all(|(_, released)| *released)
    );
}

#[tokio::test]
async fn a_configured_gateway_type_is_used_without_listing_the_types() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    let types = server.mock(|when, then| {
        when.method(GET).path(format!("{ZONE}/gateway-types"));
        then.status(200).json_body(serde_json::json!({"types": []}));
    });
    let mocks = mock_platform_creation(&server, "VPC-GW-XL", "51.15.0.7");
    mock_gateway_states(&server, "running", "ready");
    mock_platform_pool(&server, r#"{"size":2}"#);
    mock_platform_ready(&server);
    let harness = platform_harness(&server, None, Some("VPC-GW-XL"));

    harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect("provision");

    types.assert_hits_async(0).await;
    mocks.gateway.assert_hits_async(1).await;
}

#[tokio::test]
async fn without_a_configured_gateway_type_the_smallest_bandwidth_is_used() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    let mocks = mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "running", "ready");
    mock_platform_pool(&server, r#"{"size":2}"#);
    mock_platform_ready(&server);
    let harness = platform_harness(&server, None, None);

    harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect("provision");

    mocks.gateway.assert_hits_async(1).await;
}

/// @spec-offers-14
/// @spec-offers-22
#[tokio::test]
async fn a_build_failing_at_the_node_pool_releases_every_recorded_resource_in_order() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "running", "ready");
    server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools");
        then.status(500)
            .json_body(serde_json::json!({"message": "internal"}));
    });
    let deletions = mock_platform_deletions(&server);
    let harness = platform_harness(&server, None, None);

    let error = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect_err("pool creation fails");

    assert!(
        matches!(error, CoreError::Provision(ProvisionError::Provider(ref reason)) if reason.contains("500"))
    );
    assert_eq!(
        harness.inventory.released_in_order(),
        teardown_order().into_iter().skip(1).collect::<Vec<_>>()
    );
    assert!(
        harness
            .inventory
            .all()
            .iter()
            .all(|(_, released)| *released)
    );
    let [pool, cluster, gateway_network, gateway, ip, network] = deletions;
    pool.assert_hits_async(0).await;
    for mock in [cluster, gateway_network, gateway, ip, network] {
        mock.assert_hits_async(1).await;
    }
    assert!(harness.bootstrapper.calls().is_empty());
}

/// @spec-offers-23
#[tokio::test]
async fn deprovisioning_an_exclusive_plane_releases_everything_and_is_idempotent() {
    let server = mock_server().await;
    let deletions = mock_platform_deletions(&server);
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(&server, Some(exclusive_data_plane(id)), None);
    for resource in platform_resources() {
        harness.inventory.seed(id, resource);
    }

    harness.provisioner.deprovision(&id).await.expect("first");
    for mock in &deletions {
        mock.assert_hits_async(1).await;
    }
    assert_eq!(harness.inventory.released_in_order(), teardown_order());

    harness.provisioner.deprovision(&id).await.expect("second");
    for mock in &deletions {
        mock.assert_hits_async(1).await;
    }
    assert!(
        harness
            .inventory
            .all()
            .iter()
            .all(|(_, released)| *released)
    );
}

#[tokio::test]
async fn a_shared_plane_with_a_blueprint_is_released_with_the_platform_account() {
    let server = mock_server().await;
    let deletions = mock_platform_deletions(&server);
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(&server, Some(launch_data_plane(id)), None);
    for resource in platform_resources() {
        harness.inventory.seed(id, resource);
    }

    harness.provisioner.deprovision(&id).await.expect("release");

    for mock in &deletions {
        mock.assert_hits_async(1).await;
    }
}

#[tokio::test]
async fn a_delete_answered_not_found_counts_as_released() {
    let server = mock_server().await;
    for path in [
        format!("{ZONE}/gateway-networks/gn-1"),
        format!("{ZONE}/gateways/gw-1"),
        format!("{ZONE}/ips/ip-1"),
    ] {
        server.mock(|when, then| {
            when.method(DELETE).path(path);
            then.status(404).json_body(not_found());
        });
    }
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(&server, Some(exclusive_data_plane(id)), None);
    for resource in platform_resources().into_iter().skip(1).take(3) {
        harness.inventory.seed(id, resource);
    }

    harness.provisioner.deprovision(&id).await.expect("release");

    assert_eq!(harness.inventory.released_in_order().len(), 3);
}

#[tokio::test]
async fn a_gateway_that_reports_failed_fails_the_build_and_rolls_back() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "failed", "ready");
    let gateway_network = server.mock(|when, then| {
        when.method(POST).path(format!("{ZONE}/gateway-networks"));
        then.status(200)
            .json_body(serde_json::json!({"id": "gn-1", "status": "created"}));
    });
    let [_, gateway, ip] = mock_gateway_deletions(&server);
    server.mock(|when, then| {
        when.method(DELETE)
            .path("/vpc/v2/regions/fr-par/private-networks/pn-1");
        then.status(204);
    });
    mock_gone_after_delete(&server);
    let harness = platform_harness(&server, None, None);

    let error = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect_err("gateway failed");

    assert!(error.to_string().contains("gateway"), "{error}");
    gateway_network.assert_hits_async(0).await;
    gateway.assert_hits_async(1).await;
    ip.assert_hits_async(1).await;
    assert_eq!(
        harness.inventory.released_in_order(),
        vec![
            resource(ResourceKind::PublicGateway, "gw-1"),
            resource(ResourceKind::GatewayIp, "ip-1"),
            resource(ResourceKind::PrivateNetwork, "pn-1"),
        ]
    );
}

#[tokio::test]
async fn an_address_that_is_not_an_ip_fails_the_build_and_rolls_back() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    mock_platform_creation(&server, "VPC-GW-S", "not-an-ip");
    let [_, gateway, ip] = mock_gateway_deletions(&server);
    server.mock(|when, then| {
        when.method(DELETE)
            .path("/vpc/v2/regions/fr-par/private-networks/pn-1");
        then.status(204);
    });
    let harness = platform_harness(&server, None, None);

    let error = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect_err("bad address");

    assert!(matches!(error, CoreError::InternalError(_)));
    gateway.assert_hits_async(0).await;
    ip.assert_hits_async(1).await;
    assert_eq!(
        harness.inventory.released_in_order(),
        vec![
            resource(ResourceKind::GatewayIp, "ip-1"),
            resource(ResourceKind::PrivateNetwork, "pn-1"),
        ]
    );
}

#[tokio::test]
async fn without_a_platform_section_a_platform_target_is_refused_before_any_call() {
    let server = mock_server().await;
    let reads = server.mock(|when, then| {
        when.method(GET);
        then.status(200).json_body(serde_json::json!({}));
    });
    let writes = server.mock(|when, then| {
        when.method(POST);
        then.status(200).json_body(serde_json::json!({}));
    });
    let harness = harness(&server, None);

    let error = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect_err("not configured");

    assert!(matches!(error, CoreError::ProvisioningUnavailable { .. }));
    assert!(error.to_string().contains("platform"), "{error}");
    reads.assert_hits_async(0).await;
    writes.assert_hits_async(0).await;
    assert_eq!(harness.inventory.recorded(), 0);
}

#[tokio::test]
async fn resizing_a_platform_plane_is_refused() {
    let server = mock_server().await;
    let patch = server.mock(|when, then| {
        when.method(PATCH);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(&server, Some(exclusive_data_plane(id)), None);
    harness
        .inventory
        .seed(id, resource(ResourceKind::Cluster, "cl-1"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-1"));

    let error = harness
        .provisioner
        .resize(&id, &profile("kapsule-dedicated-4", "PRO2-S"))
        .await
        .expect_err("refused");

    assert!(error.to_string().contains("customer"), "{error}");
    patch.assert_hits_async(0).await;
}

#[tokio::test]
async fn a_customer_pool_never_sends_public_ip_disabled() {
    let server = mock_server().await;
    mock_creation(&server);
    let pool = server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools")
            .matches(without_public_ip_disabled);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "scaling"}));
    });
    mock_ready(&server);
    let harness = harness(&server, None);

    harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect("provision");

    pool.assert_hits_async(1).await;
}

fn mock_reshape_cluster(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/instance/v1/zones/fr-par-1/products/servers")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200).json_body(serde_json::json!({
            "servers": {
                "DEV1-M": {"hourly_price": 0.02, "ncpus": 3, "ram": 4 * GIB},
                "DEV1-L": {"hourly_price": 0.04, "ncpus": 4, "ram": 8 * GIB}
            }
        }));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "ready", "type": "kapsule"}));
    });
}

fn reshape_harness(server: &MockServer) -> (Harness, DataPlaneId) {
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(server, Some(launch_data_plane(id)), None);
    harness
        .inventory
        .seed(id, resource(ResourceKind::Cluster, "cl-1"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-1"));
    (harness, id)
}

fn mock_old_pool(server: &MockServer, node_type: &str, size: u32) {
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-1")
            .matches(not_deleted_yet);
        then.status(200).json_body(serde_json::json!({
            "id": "pool-1", "status": "ready", "node_type": node_type, "size": size
        }));
    });
}

fn a_replacement_pool(request: &HttpMockRequest) -> bool {
    let Some(body) = request.body.as_deref() else {
        return false;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    let name = body["name"].as_str().unwrap_or_default();
    let token = name.strip_prefix("autharie-pool-").unwrap_or_default();
    token.len() == 8
        && token.chars().all(|c| c.is_ascii_hexdigit())
        && body["node_type"] == "DEV1-L"
        && body["size"] == 1
        && body["min_size"] == 1
        && body["max_size"] == 3
        && body["autoscaling"] == true
        && body["autohealing"] == true
        && body["public_ip_disabled"] == true
        && body["zone"] == "fr-par-1"
        && body["tags"][0] == "autharie"
}

fn mock_replacement_pool<'a>(server: &'a MockServer, status: &str) -> httpmock::Mock<'a> {
    let creation = server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools")
            .header("x-auth-token", PLATFORM_KEY)
            .matches(a_replacement_pool);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-2", "status": "scaling"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-2")
            .matches(not_deleted_yet);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-2", "status": status}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-2")
            .matches(already_deleted);
        then.status(404).json_body(not_found());
    });
    creation
}

fn mock_pool_deletion<'a>(server: &'a MockServer, pool: &str) -> httpmock::Mock<'a> {
    server.mock(|when, then| {
        when.method(DELETE)
            .path(format!("/k8s/v1/regions/fr-par/pools/{pool}"))
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200)
            .json_body(serde_json::json!({"id": pool, "status": "deleting"}));
    })
}

fn mock_old_pool_gone_after_delete(server: &MockServer) {
    server.mock(|when, then| {
        when.method(DELETE).matches(record_deletion);
        then.status(500);
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-1")
            .matches(already_deleted);
        then.status(404).json_body(not_found());
    });
}

fn bigger_shape(node_type: &str) -> ClusterShape {
    ClusterShape::new(node_type, 1, 3, 100).expect("a shape")
}

/// @spec-shape-8
#[tokio::test]
async fn a_reshape_keeping_the_node_type_patches_the_pool_and_sizes_the_capacity_for_the_new_maximum()
 {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-M", 5);
    let patch = server.mock(|when, then| {
        when.method(PATCH)
            .path("/k8s/v1/regions/fr-par/pools/pool-1")
            .header("x-auth-token", PLATFORM_KEY)
            .json_body_partial(r#"{"autoscaling":true,"min_size":1,"max_size":3,"size":3}"#);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let creation = server.mock(|when, then| {
        when.method(POST).path_contains("/pools");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-9"}));
    });
    let (harness, id) = reshape_harness(&server);

    let capacity = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-M"))
        .await
        .expect("reshaped");

    patch.assert_hits_async(1).await;
    creation.assert_hits_async(0).await;
    assert_eq!(capacity.cpu_millis(), 9_000);
    assert_eq!(capacity.memory_mib(), 12_288);
    assert_eq!(capacity.storage_gib(), 100);
    assert!(harness.inventory.released_in_order().is_empty());
}

#[tokio::test]
async fn a_reshape_to_a_fixed_size_patches_the_pool_without_bounds() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-M", 3);
    let patch = server.mock(|when, then| {
        when.method(PATCH)
            .path("/k8s/v1/regions/fr-par/pools/pool-1")
            .json_body_partial(r#"{"autoscaling":false,"size":2}"#);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let (harness, id) = reshape_harness(&server);

    harness
        .provisioner
        .reshape(
            &id,
            &ClusterShape::new("DEV1-M", 2, 2, 40).expect("a shape"),
        )
        .await
        .expect("reshaped");

    patch.assert_hits_async(1).await;
}

/// @spec-shape-9
#[tokio::test]
async fn a_reshape_to_another_node_type_builds_the_new_pool_then_removes_the_old_one() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-M", 3);
    mock_old_pool_gone_after_delete(&server);
    let creation = mock_replacement_pool(&server, "ready");
    let delete_old = mock_pool_deletion(&server, "pool-1");
    let delete_new = mock_pool_deletion(&server, "pool-2");
    let (harness, id) = reshape_harness(&server);

    let capacity = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-L"))
        .await
        .expect("reshaped");

    creation.assert_hits_async(1).await;
    delete_old.assert_hits_async(1).await;
    delete_new.assert_hits_async(0).await;
    assert_eq!(capacity.cpu_millis(), 12_000);
    assert_eq!(capacity.memory_mib(), 24_576);
    assert_eq!(
        harness.inventory.all(),
        vec![
            (resource(ResourceKind::Cluster, "cl-1"), false),
            (resource(ResourceKind::NodePool, "pool-1"), true),
            (resource(ResourceKind::NodePool, "pool-2"), false),
        ]
    );
    assert_eq!(
        harness.inventory.released_in_order(),
        vec![resource(ResourceKind::NodePool, "pool-1")]
    );
}

/// @spec-shape-10
#[tokio::test]
async fn a_replacement_pool_that_never_becomes_ready_is_removed_and_the_old_one_stays() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-M", 3);
    mock_old_pool_gone_after_delete(&server);
    let creation = mock_replacement_pool(&server, "scaling");
    let delete_old = mock_pool_deletion(&server, "pool-1");
    let delete_new = mock_pool_deletion(&server, "pool-2");
    let (harness, id) = reshape_harness(&server);

    let error = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-L"))
        .await
        .expect_err("never ready");

    assert!(
        matches!(
            error,
            CoreError::Provision(ProvisionError::NodePoolNeverConverged)
        ),
        "{error}"
    );
    creation.assert_hits_async(1).await;
    delete_new.assert_hits_async(1).await;
    delete_old.assert_hits_async(0).await;
    assert_eq!(
        harness.inventory.all(),
        vec![
            (resource(ResourceKind::Cluster, "cl-1"), false),
            (resource(ResourceKind::NodePool, "pool-1"), false),
            (resource(ResourceKind::NodePool, "pool-2"), true),
        ]
    );
}

#[tokio::test]
async fn a_pool_already_gone_from_an_earlier_reshape_is_released_and_skipped() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/pools/pool-0");
        then.status(404).json_body(not_found());
    });
    mock_old_pool(&server, "DEV1-M", 3);
    let patch = server.mock(|when, then| {
        when.method(PATCH)
            .path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(&server, Some(launch_data_plane(id)), None);
    harness
        .inventory
        .seed(id, resource(ResourceKind::Cluster, "cl-1"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-0"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-1"));

    harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-M"))
        .await
        .expect("reshaped");

    patch.assert_hits_async(1).await;
    assert_eq!(
        harness.inventory.released_in_order(),
        vec![resource(ResourceKind::NodePool, "pool-0")]
    );
}

#[tokio::test]
async fn a_second_live_pool_left_by_an_earlier_reshape_is_removed_after_the_reshape() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    server.mock(|when, then| {
        when.method(DELETE).matches(record_deletion);
        then.status(500);
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-0")
            .matches(not_deleted_yet);
        then.status(200).json_body(serde_json::json!({
            "id": "pool-0", "status": "ready", "node_type": "DEV1-M", "size": 1
        }));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-0")
            .matches(already_deleted);
        then.status(404).json_body(not_found());
    });
    mock_old_pool(&server, "DEV1-L", 1);
    let delete_leftover = mock_pool_deletion(&server, "pool-0");
    let delete_kept = mock_pool_deletion(&server, "pool-1");
    let patch = server.mock(|when, then| {
        when.method(PATCH)
            .path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });
    let creation = server.mock(|when, then| {
        when.method(POST).path_contains("/pools");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-9"}));
    });
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(&server, Some(launch_data_plane(id)), None);
    harness
        .inventory
        .seed(id, resource(ResourceKind::Cluster, "cl-1"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-0"));
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-1"));

    harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-L"))
        .await
        .expect("reshaped");

    delete_leftover.assert_hits_async(1).await;
    delete_kept.assert_hits_async(0).await;
    creation.assert_hits_async(0).await;
    patch.assert_hits_async(1).await;
    assert_eq!(
        harness.inventory.released_in_order(),
        vec![resource(ResourceKind::NodePool, "pool-0")]
    );
}

#[tokio::test]
async fn a_customer_cluster_is_never_reshaped() {
    let server = mock_server().await;
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(
        &server,
        Some(customer_data_plane(id, CloudCredentialId(Uuid::new_v4()))),
        None,
    );
    let touched = server.mock(|when, then| {
        when.any_request();
        then.status(200).json_body(serde_json::json!({}));
    });

    let error = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-M"))
        .await
        .expect_err("refused");

    assert!(error.to_string().contains("platform"), "{error}");
    touched.assert_hits_async(0).await;
}

struct DevMocks<'a> {
    security_group: httpmock::Mock<'a>,
    rules: [httpmock::Mock<'a>; 2],
    gateway: httpmock::Mock<'a>,
}

fn a_closed_security_group(request: &HttpMockRequest) -> bool {
    let Some(body) = request.body.as_deref() else {
        return false;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    body["project"] == "proj-platform"
        && body["inbound_default_policy"] == "drop"
        && body["outbound_default_policy"] == "accept"
        && body["stateful"] == true
        && body["tags"][0] == "autharie"
}

fn a_pool_with_the_security_group_and_public_nodes(request: &HttpMockRequest) -> bool {
    let Some(body) = request.body.as_deref() else {
        return false;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    body["security_group_id"] == "sg-1"
        && body.get("public_ip_disabled").is_none()
        && body.get("min_size").is_none()
        && body["size"] == 1
        && body["autoscaling"] == false
}

fn mock_dev_pool(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools")
            .header("x-auth-token", PLATFORM_KEY)
            .matches(a_pool_with_the_security_group_and_public_nodes);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1", "status": "scaling"}));
    })
}

fn mock_dev_creation(server: &MockServer) -> DevMocks<'_> {
    let security_group = server.mock(|when, then| {
        when.method(POST)
            .path("/instance/v1/zones/fr-par-1/security_groups")
            .header("x-auth-token", PLATFORM_KEY)
            .matches(a_closed_security_group);
        then.status(200)
            .json_body(serde_json::json!({"security_group": {"id": "sg-1"}}));
    });
    let rules = [80, 443].map(|port| {
        server.mock(|when, then| {
            when.method(POST)
                .path("/instance/v1/zones/fr-par-1/security_groups/sg-1/rules")
                .header("x-auth-token", PLATFORM_KEY)
                .json_body_partial(format!(
                    r#"{{"protocol":"TCP","direction":"inbound","action":"accept","ip_range":"0.0.0.0/0","dest_port_from":{port},"dest_port_to":{port}}}"#
                ));
            then.status(200)
                .json_body(serde_json::json!({"rule": {"id": format!("rule-{port}")}}));
        })
    });
    server.mock(|when, then| {
        when.method(POST)
            .path("/vpc/v2/regions/fr-par/private-networks")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200)
            .json_body(serde_json::json!({"id": "pn-1"}));
    });
    server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(200)
            .json_body(serde_json::json!({"id": "cl-1", "status": "creating", "type": "kapsule"}));
    });
    let gateway = server.mock(|when, then| {
        when.path_contains("/vpc-gw/");
        then.status(500);
    });
    DevMocks {
        security_group,
        rules,
        gateway,
    }
}

/// @spec-devoff-2
/// @spec-devoff-3
/// @spec-devoff-4
#[tokio::test]
async fn a_dev_build_has_a_closed_security_group_public_nodes_no_gateway_and_the_nodes_name() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    let mocks = mock_dev_creation(&server);
    let pool = mock_dev_pool(&server);
    mock_platform_ready(&server);
    let harness = platform_harness(&server, None, None);

    let cluster = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Dev))
        .await
        .expect("provision");

    mocks.security_group.assert_hits_async(1).await;
    for rule in &mocks.rules {
        rule.assert_hits_async(1).await;
    }
    pool.assert_hits_async(1).await;
    mocks.gateway.assert_hits_async(0).await;
    assert_eq!(
        harness.inventory.all(),
        vec![
            (resource(ResourceKind::PrivateNetwork, "pn-1"), false),
            (resource(ResourceKind::SecurityGroup, "sg-1"), false),
            (resource(ResourceKind::Cluster, "cl-1"), false),
            (resource(ResourceKind::NodePool, "pool-1"), false),
        ]
    );
    assert_eq!(
        cluster.gateway_address.as_deref(),
        Some("cl-1.nodes.k8s.fr-par.scw.cloud")
    );
    assert_eq!(cluster.egress_address, None);
    assert_eq!(
        harness.bootstrapper.targets(),
        vec![BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Dev
        }]
    );
}

#[tokio::test]
async fn a_starter_build_reports_no_gateway_address() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_gateway_types(&server);
    mock_platform_creation(&server, "VPC-GW-S", "51.15.0.7");
    mock_gateway_states(&server, "running", "ready");
    mock_platform_pool(&server, r#"{"public_ip_disabled":true}"#);
    mock_platform_ready(&server);
    let harness = platform_harness(&server, None, None);

    let cluster = harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Starter))
        .await
        .expect("provision");

    assert_eq!(cluster.gateway_address, None);
}

#[tokio::test]
async fn a_dev_build_that_fails_rolls_back_the_security_group_after_the_cluster() {
    let server = mock_server().await;
    mock_platform_catalog(&server);
    mock_dev_creation(&server);
    server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools");
        then.status(500)
            .json_body(serde_json::json!({"message": "internal"}));
    });
    let [pool, cluster, security_group, network] = mock_dev_deletions(&server);
    let harness = platform_harness(&server, None, None);

    harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Dev))
        .await
        .expect_err("pool creation fails");

    pool.assert_hits_async(0).await;
    for mock in [cluster, security_group, network] {
        mock.assert_hits_async(1).await;
    }
    assert_eq!(
        harness.inventory.released_in_order(),
        vec![
            resource(ResourceKind::Cluster, "cl-1"),
            resource(ResourceKind::SecurityGroup, "sg-1"),
            resource(ResourceKind::PrivateNetwork, "pn-1"),
        ]
    );
}

fn mock_dev_deletions(server: &MockServer) -> [httpmock::Mock<'_>; 4] {
    let [pool, cluster, _, _, _, network] = mock_platform_deletions(server);
    let security_group = server.mock(|when, then| {
        when.method(DELETE)
            .path("/instance/v1/zones/fr-par-1/security_groups/sg-1")
            .header("x-auth-token", PLATFORM_KEY);
        then.status(204);
    });
    [pool, cluster, security_group, network]
}

/// @spec-devoff-5
#[tokio::test]
async fn tearing_down_a_dev_plane_deletes_the_security_group_after_the_pool_and_the_cluster() {
    let server = mock_server().await;
    let deletions = mock_dev_deletions(&server);
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(&server, Some(exclusive_data_plane(id)), None);
    for resource in [
        resource(ResourceKind::PrivateNetwork, "pn-1"),
        resource(ResourceKind::SecurityGroup, "sg-1"),
        resource(ResourceKind::Cluster, "cl-1"),
        resource(ResourceKind::NodePool, "pool-1"),
    ] {
        harness.inventory.seed(id, resource);
    }

    harness.provisioner.deprovision(&id).await.expect("release");

    for mock in &deletions {
        mock.assert_hits_async(1).await;
    }
    assert_eq!(
        harness.inventory.released_in_order(),
        vec![
            resource(ResourceKind::NodePool, "pool-1"),
            resource(ResourceKind::Cluster, "cl-1"),
            resource(ResourceKind::SecurityGroup, "sg-1"),
            resource(ResourceKind::PrivateNetwork, "pn-1"),
        ]
    );
}

fn a_dev_replacement_pool(request: &HttpMockRequest) -> bool {
    let Some(body) = request.body.as_deref() else {
        return false;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    body["node_type"] == "DEV1-L"
        && body["security_group_id"] == "sg-1"
        && body.get("public_ip_disabled").is_none()
}

/// @spec-devoff-6
#[tokio::test]
async fn a_reshape_of_a_dev_cluster_keeps_public_nodes_and_the_security_group() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-M", 1);
    mock_old_pool_gone_after_delete(&server);
    let creation = server.mock(|when, then| {
        when.method(POST)
            .path("/k8s/v1/regions/fr-par/clusters/cl-1/pools")
            .header("x-auth-token", PLATFORM_KEY)
            .matches(a_dev_replacement_pool);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-2", "status": "scaling"}));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/k8s/v1/regions/fr-par/pools/pool-2")
            .matches(not_deleted_yet);
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-2", "status": "ready"}));
    });
    mock_pool_deletion(&server, "pool-1");
    let (harness, id) = reshape_harness(&server);
    harness
        .inventory
        .seed(id, resource(ResourceKind::SecurityGroup, "sg-1"));

    harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-L"))
        .await
        .expect("reshaped");

    creation.assert_hits_async(1).await;
}
