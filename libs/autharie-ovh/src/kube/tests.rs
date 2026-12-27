use super::fakes::{FakeBootstrapper, FakeInventory};
use super::*;
use crate::dns::{OvhConfig, OvhDnsProvider};
use autharie_domain::{
    dataplane::{
        cloud_provider::{
            ControlPlaneKind, ControlPlaneOffer, ControlPlaneOfferId, Money, NodeType,
        },
        cluster_profile::{ClusterMode, Replication},
        credential::CloudCredentialId,
    },
    deployments::DeploymentId,
    dns::DnsProvider,
    generate_uuid_v7,
};
use httpmock::{
    Method::{DELETE, GET, POST},
    Mock, MockServer,
};
use std::sync::Arc;

const PROJECT: &str = "proj";
const KUBE: &str = "/cloud/project/proj/kube";
const KUBE_ONE: &str = "/cloud/project/proj/kube/kube-1";

type Provisioner = OvhKubeProvisioner<FakeInventory, FakeBootstrapper>;

fn config(server: &MockServer) -> OvhKubeConfig {
    OvhKubeConfig {
        endpoint: server.base_url(),
        application_key: "ak".to_string(),
        application_secret: SecretString::new("as"),
        consumer_key: SecretString::new("ck"),
        project_id: PROJECT.to_string(),
        dev_flavor: "d2-4".to_string(),
        starter_flavor: "d2-4".to_string(),
        starter_nodes: 3,
        gateway_model: "s".to_string(),
        kube_version: "1.36".to_string(),
        plan: "free".to_string(),
        poll_interval: Duration::from_millis(2),
        poll_attempts: 400,
    }
}

fn provisioner(server: &MockServer, inventory: FakeInventory) -> (Provisioner, FakeBootstrapper) {
    let bootstrapper = FakeBootstrapper::default();
    let provisioner = OvhKubeProvisioner::new(config(server), inventory, bootstrapper.clone())
        .expect("client builds");
    (provisioner, bootstrapper)
}

fn dev_request(id: DataPlaneId, blueprint: ClusterBlueprint) -> ProvisionRequest {
    ProvisionRequest {
        data_plane_id: id,
        owner: None,
        region: Region::new("GRA11"),
        minimum: DeploymentResources {
            cpu_millis: 500,
            memory_mib: 512,
            storage_gib: 5,
        },
        target: ProvisionTarget::Platform {
            provider: Provider::Ovh,
            blueprint,
            shape: ClusterShape::new("d2-4", 1, 1, 20).expect("a shape"),
        },
    }
}

fn new_id() -> DataPlaneId {
    DataPlaneId(generate_uuid_v7())
}

fn time_mock(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path("/auth/time");
        then.status(200).body("1700000000");
    });
}

fn flavors_mock<'a>(server: &'a MockServer, state: &str) -> Mock<'a> {
    server.mock(|when, then| {
        when.method(GET)
            .path("/cloud/project/proj/capabilities/kube/flavors")
            .query_param("region", "GRA11");
        then.status(200).json_body(json!([
            {"name": "b2-7", "vCPUs": 2, "ram": 7, "state": "available", "category": "b", "gpus": 0},
            {"name": "d2-4", "vCPUs": 2, "ram": 4, "state": state, "category": "d", "gpus": 0}
        ]));
    })
}

fn list_mock<'a>(server: &'a MockServer, ids: &[&str]) -> Mock<'a> {
    server.mock(|when, then| {
        when.method(GET).path(KUBE);
        then.status(200).json_body(json!(ids));
    })
}

fn named_cluster_mock(server: &MockServer, id: DataPlaneId) -> Mock<'_> {
    server.mock(|when, then| {
        when.method(GET).path(KUBE_ONE);
        then.status(200).json_body(json!({
            "id": "kube-1",
            "name": format!("autharie-{id}"),
            "status": "READY",
            "nodesUrl": "kube-1.nodes.example.net"
        }));
    })
}

fn create_mock<'a>(server: &'a MockServer, id: DataPlaneId) -> Mock<'a> {
    list_mock(server, &[]);
    server.mock(|when, then| {
        when.method(POST).path(KUBE).json_body_partial(
            json!({
                "name": format!("autharie-{id}"),
                "region": "GRA11",
                "version": "1.36",
                "plan": "free",
                "updatePolicy": "MINIMAL_DOWNTIME",
                "nodepool": {
                    "name": "default",
                    "flavorName": "d2-4",
                    "desiredNodes": 1,
                    "minNodes": 1,
                    "maxNodes": 1,
                    "autoscale": false,
                    "monthlyBilled": false,
                    "antiAffinity": false
                }
            })
            .to_string(),
        );
        then.status(200).json_body(json!({
            "id": "kube-1", "status": "INSTALLING", "nodesUrl": "kube-1.nodes.example.net"
        }));
    })
}

fn cluster_mock<'a>(server: &'a MockServer, status: &str) -> Mock<'a> {
    server.mock(|when, then| {
        when.method(GET).path(KUBE_ONE);
        then.status(200).json_body(json!({
            "id": "kube-1", "status": status, "nodesUrl": "kube-1.nodes.example.net"
        }));
    })
}

fn pool_mock<'a>(server: &'a MockServer, status: &str, available: u32) -> Mock<'a> {
    server.mock(|when, then| {
        when.method(GET).path(format!("{KUBE_ONE}/nodepool"));
        then.status(200)
            .json_body(json!([{"status": status, "availableNodes": available}]));
    })
}

fn nodes_mock<'a>(server: &'a MockServer, statuses: &[&str]) -> Mock<'a> {
    let nodes: Vec<_> = statuses.iter().map(|s| json!({"status": s})).collect();
    server.mock(|when, then| {
        when.method(GET).path(format!("{KUBE_ONE}/node"));
        then.status(200).json_body(json!(nodes));
    })
}

fn kubeconfig_mock(server: &MockServer) -> Mock<'_> {
    server.mock(|when, then| {
        when.method(POST).path(format!("{KUBE_ONE}/kubeconfig"));
        then.status(200)
            .json_body(json!({"content": "apiVersion: v1"}));
    })
}

fn delete_mock(server: &MockServer) -> Mock<'_> {
    server.mock(|when, then| {
        when.method(DELETE).path(KUBE_ONE);
        then.status(202);
    })
}

async fn until_polled(mock: &Mock<'_>, hits: usize) {
    while mock.hits() < hits {
        sleep(Duration::from_millis(1)).await;
    }
}

fn seeded(id: DataPlaneId) -> FakeInventory {
    let inventory = FakeInventory::default();
    inventory.seed(
        id,
        ProvisionedResource {
            kind: ResourceKind::Cluster,
            provider_id: "kube-1".to_string(),
        },
    );
    inventory
}

fn cluster_row(released: bool) -> (ProvisionedResource, bool) {
    (
        ProvisionedResource {
            kind: ResourceKind::Cluster,
            provider_id: "kube-1".to_string(),
        },
        released,
    )
}

/// @spec-ovhdev-3
#[tokio::test]
async fn a_dev_build_records_the_cluster_before_it_polls_and_hands_over_the_nodes_url() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    let flavors = flavors_mock(&server, "available");
    let create = create_mock(&server, id);
    let cluster = cluster_mock(&server, "READY");
    let pool = pool_mock(&server, "READY", 1);
    let kubeconfig = kubeconfig_mock(&server);
    let (inventory, gate) = FakeInventory::gated_records();
    let (provisioner, bootstrapper) = provisioner(&server, inventory.clone());
    let provisioner = Arc::new(provisioner);

    let build = tokio::spawn({
        let provisioner = Arc::clone(&provisioner);
        async move {
            provisioner
                .provision(dev_request(id, ClusterBlueprint::Dev))
                .await
        }
    });
    gate.reached().await;

    flavors.assert_hits(1);
    create.assert_hits(1);
    assert_eq!(
        cluster.hits(),
        0,
        "nothing is polled before the record lands"
    );
    assert_eq!(pool.hits(), 0);
    kubeconfig.assert_hits(0);

    gate.open();
    let built = build.await.expect("task").expect("a built cluster");

    assert_eq!(inventory.all(), vec![cluster_row(false)]);
    assert!(cluster.hits() >= 1);
    kubeconfig.assert_hits(1);
    assert_eq!(
        built.gateway_address.as_deref(),
        Some("kube-1.nodes.example.net")
    );
    assert_eq!(built.egress_address, None);
    assert_eq!(
        built.capacity,
        Capacity::new(2000, 4096, 20).expect("capacity")
    );
    assert_eq!(
        bootstrapper.calls(),
        vec![(
            BootstrapTarget::Platform {
                provider: Provider::Ovh,
                blueprint: ClusterBlueprint::Dev
            },
            "apiVersion: v1".to_string()
        )]
    );
}

/// @spec-ovhdev-4
#[tokio::test]
async fn a_cluster_over_quota_fails_the_build_and_is_deleted_and_released() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    create_mock(&server, id);
    let mut cluster = cluster_mock(&server, "USER_QUOTA_ERROR");
    let delete = delete_mock(&server);
    let (provisioner, bootstrapper) = provisioner(&server, FakeInventory::default());
    let inventory = provisioner.inventory.clone();
    let build = provisioner.provision(dev_request(id, ClusterBlueprint::Dev));

    let gone = async {
        until_polled(&cluster, 2).await;
        cluster.delete();
    };
    let (outcome, ()) = tokio::join!(build, gone);

    assert!(matches!(
        outcome,
        Err(CoreError::Provision(ProvisionError::QuotaExceeded))
    ));
    delete.assert_hits(1);
    assert_eq!(inventory.all(), vec![cluster_row(true)]);
    assert!(bootstrapper.calls().is_empty());
}

#[tokio::test]
async fn a_pool_node_out_of_stock_is_a_region_without_capacity() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    create_mock(&server, id);
    let mut cluster = cluster_mock(&server, "INSTALLING");
    pool_mock(&server, "INSTALLING", 0);
    nodes_mock(&server, &["FLAVOR_OUT_OF_STOCK_ERROR"]);
    delete_mock(&server);
    let (provisioner, _) = provisioner(&server, FakeInventory::default());
    let build = provisioner.provision(dev_request(id, ClusterBlueprint::Dev));

    let gone = async {
        until_polled(&cluster, 2).await;
        cluster.delete();
    };
    let (outcome, ()) = tokio::join!(build, gone);

    assert!(matches!(
        outcome,
        Err(CoreError::Provision(ProvisionError::RegionUnavailable))
    ));
}

#[tokio::test]
async fn a_flavor_the_region_does_not_offer_builds_nothing() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "unavailable");
    let create = create_mock(&server, id);
    let (provisioner, _) = provisioner(&server, FakeInventory::default());

    let outcome = provisioner
        .provision(dev_request(id, ClusterBlueprint::Dev))
        .await;

    assert!(matches!(
        outcome,
        Err(CoreError::Provision(ProvisionError::RegionUnavailable))
    ));
    create.assert_hits(0);
    assert!(provisioner.inventory.all().is_empty());
}

#[tokio::test]
async fn a_pool_that_never_gets_its_node_ends_not_converged_and_is_cleaned_up() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    create_mock(&server, id);
    let mut cluster = cluster_mock(&server, "INSTALLING");
    pool_mock(&server, "INSTALLING", 0);
    nodes_mock(&server, &["INSTALLING"]);
    delete_mock(&server);
    let mut config = config(&server);
    config.poll_attempts = 4;
    let provisioner = OvhKubeProvisioner::new(
        config,
        FakeInventory::default(),
        FakeBootstrapper::default(),
    )
    .expect("client builds");
    let build = provisioner.provision(dev_request(id, ClusterBlueprint::Dev));

    let gone = async {
        until_polled(&cluster, 5).await;
        cluster.delete();
    };
    let (outcome, ()) = tokio::join!(build, gone);

    assert!(matches!(
        outcome,
        Err(CoreError::Provision(ProvisionError::NodePoolNeverConverged))
    ));
    assert_eq!(provisioner.inventory.all(), vec![cluster_row(true)]);
}

#[tokio::test]
async fn a_cluster_that_cannot_be_recorded_is_deleted_and_the_error_returned() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    create_mock(&server, id);
    let delete = delete_mock(&server);
    let cluster = cluster_mock(&server, "INSTALLING");
    let (provisioner, _) = provisioner(&server, FakeInventory::refusing_records());

    let outcome = provisioner
        .provision(dev_request(id, ClusterBlueprint::Dev))
        .await;

    assert!(matches!(outcome, Err(CoreError::InternalError(_))));
    delete.assert_hits(1);
    assert_eq!(cluster.hits(), 0);
}

/// @spec-ovhdev-5
#[tokio::test]
async fn teardown_deletes_polls_until_the_cluster_is_gone_and_releases_the_row() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    let delete = delete_mock(&server);
    let mut cluster = cluster_mock(&server, "DELETING");
    let (provisioner, _) = provisioner(&server, seeded(id));

    let teardown = provisioner.deprovision(&id);
    let gone = async {
        until_polled(&cluster, 3).await;
        cluster.delete();
    };
    let (outcome, ()) = tokio::join!(teardown, gone);

    outcome.expect("torn down");
    delete.assert_hits(1);
    assert_eq!(provisioner.inventory.all(), vec![cluster_row(true)]);
}

/// @spec-ovhdev-5
#[tokio::test]
async fn a_404_on_delete_counts_as_done_and_teardown_is_idempotent() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    let (provisioner, _) = provisioner(&server, seeded(id));

    provisioner.deprovision(&id).await.expect("already gone");
    provisioner.deprovision(&id).await.expect("nothing left");

    assert_eq!(provisioner.inventory.all(), vec![cluster_row(true)]);
}

#[tokio::test]
async fn a_cluster_that_never_disappears_fails_the_teardown_and_stays_unreleased() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    delete_mock(&server);
    cluster_mock(&server, "DELETING");
    let mut config = config(&server);
    config.poll_attempts = 3;
    let provisioner = OvhKubeProvisioner::new(config, seeded(id), FakeBootstrapper::default())
        .expect("client builds");

    let outcome = provisioner.deprovision(&id).await;

    assert!(matches!(outcome, Err(CoreError::InternalError(_))));
    assert_eq!(provisioner.inventory.all(), vec![cluster_row(false)]);
}

/// @spec-ovhstarter-1
#[tokio::test]
async fn a_launch_blueprint_is_refused_without_a_call() {
    let server = MockServer::start();
    let anything = server.mock(|when, then| {
        when.any_request();
        then.status(200);
    });
    let (provisioner, _) = provisioner(&server, FakeInventory::default());

    let outcome = provisioner
        .provision(dev_request(new_id(), ClusterBlueprint::Launch))
        .await;

    assert!(matches!(
        outcome,
        Err(CoreError::ProvisioningUnavailable { .. })
    ));
    anything.assert_hits(0);
}

/// @spec-dparch-7
#[tokio::test]
async fn a_build_the_bootstrapper_refuses_never_reaches_the_provider() {
    let server = MockServer::start();
    let anything = server.mock(|when, then| {
        when.any_request();
        then.status(200);
    });
    let provisioner = OvhKubeProvisioner::new(
        config(&server),
        FakeInventory::default(),
        FakeBootstrapper::refusing(),
    )
    .expect("provisioner");

    let error = provisioner
        .provision(dev_request(new_id(), ClusterBlueprint::Dev))
        .await
        .unwrap_err();

    assert!(error.to_string().contains("refused"), "{error}");
    anything.assert_hits(0);
}

#[tokio::test]
async fn a_customer_target_is_refused_without_a_call() {
    let server = MockServer::start();
    let anything = server.mock(|when, then| {
        when.any_request();
        then.status(200);
    });
    let (provisioner, _) = provisioner(&server, FakeInventory::default());
    let mut request = dev_request(new_id(), ClusterBlueprint::Dev);
    request.target = ProvisionTarget::Customer {
        credential_id: CloudCredentialId(generate_uuid_v7()),
        profile: dev_profile(),
        deployment_id: DeploymentId(generate_uuid_v7()),
    };

    let outcome = provisioner.provision(request).await;

    assert!(matches!(
        outcome,
        Err(CoreError::ProvisioningUnavailable { .. })
    ));
    anything.assert_hits(0);
}

fn dev_profile() -> ClusterProfile {
    ClusterProfile::restore(
        ClusterMode::Dev,
        ControlPlaneOffer {
            id: ControlPlaneOfferId::new("free"),
            kind: ControlPlaneKind::Mutualized,
            monthly_price: Money::ZERO,
        },
        NodeType::new("d2-4"),
        1,
        1,
        Replication::new(1).expect("replication"),
    )
    .expect("a dev profile")
}

#[tokio::test]
async fn resize_and_reshape_are_unavailable_on_a_fixed_node() {
    let server = MockServer::start();
    let (provisioner, _) = provisioner(&server, FakeInventory::default());
    let id = new_id();
    let shape = ClusterShape::new("d2-4", 1, 1, 20).expect("a shape");

    assert!(matches!(
        provisioner.resize(&id, &dev_profile()).await,
        Err(CoreError::ProvisioningUnavailable { .. })
    ));
    assert!(matches!(
        provisioner.reshape(&id, &shape).await,
        Err(CoreError::ProvisioningUnavailable { .. })
    ));
}

/// @spec-ovhdev-8
#[tokio::test]
async fn a_dns_call_and_a_kube_call_both_carry_the_four_signing_headers() {
    let server = MockServer::start();
    time_mock(&server);
    let dns = server.mock(|when, then| {
        when.method(GET)
            .path("/domain/zone/autharie.fr/record")
            .header_exists("X-Ovh-Application")
            .header_exists("X-Ovh-Consumer")
            .header_exists("X-Ovh-Timestamp")
            .header_exists("X-Ovh-Signature");
        then.status(200).json_body(json!([]));
    });
    let flavors = server.mock(|when, then| {
        when.method(GET)
            .path("/cloud/project/proj/capabilities/kube/flavors")
            .header_exists("X-Ovh-Application")
            .header_exists("X-Ovh-Consumer")
            .header_exists("X-Ovh-Timestamp")
            .header_exists("X-Ovh-Signature");
        then.status(200).json_body(json!([]));
    });
    let provider = OvhDnsProvider::new(OvhConfig {
        endpoint: server.base_url(),
        application_key: "ak".to_string(),
        application_secret: "as".to_string(),
        consumer_key: "ck".to_string(),
        zone: "autharie.fr".to_string(),
    })
    .expect("client builds");
    let (provisioner, _) = provisioner(&server, FakeInventory::default());

    provider
        .delete_record("tenant.autharie.fr")
        .await
        .expect("dns call");
    let _ = provisioner
        .provision(dev_request(new_id(), ClusterBlueprint::Dev))
        .await;

    dns.assert();
    flavors.assert();
}

#[tokio::test]
async fn a_cluster_an_earlier_attempt_created_is_taken_over_instead_of_created_again() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    list_mock(&server, &["kube-1"]);
    named_cluster_mock(&server, id);
    pool_mock(&server, "READY", 1);
    kubeconfig_mock(&server);
    let create = server.mock(|when, then| {
        when.method(POST).path(KUBE);
        then.status(200)
            .json_body(json!({"id": "kube-2", "status": "INSTALLING"}));
    });
    let (provisioner, bootstrapper) = provisioner(&server, FakeInventory::default());

    let built = provisioner
        .provision(dev_request(id, ClusterBlueprint::Dev))
        .await
        .expect("the existing cluster is built on");

    create.assert_hits(0);
    assert_eq!(provisioner.inventory.all(), vec![cluster_row(false)]);
    assert_eq!(bootstrapper.calls().len(), 1);
    assert_eq!(
        built.gateway_address.as_deref(),
        Some("kube-1.nodes.example.net")
    );
}

#[tokio::test]
async fn a_cluster_of_another_data_plane_is_not_taken_over() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    list_mock(&server, &["kube-1"]);
    named_cluster_mock(&server, new_id());
    let create = server.mock(|when, then| {
        when.method(POST).path(KUBE);
        then.status(400).body("stop here");
    });
    let (provisioner, _) = provisioner(&server, FakeInventory::default());

    let outcome = provisioner
        .provision(dev_request(id, ClusterBlueprint::Dev))
        .await;

    assert!(outcome.is_err());
    create.assert_hits(1);
    assert!(provisioner.inventory.all().is_empty());
}

#[tokio::test]
async fn a_creation_that_went_unanswered_but_happened_is_recorded() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    let mut empty = list_mock(&server, &[]);
    let create = server.mock(|when, then| {
        when.method(POST).path(KUBE);
        then.status(503).delay(Duration::from_millis(200));
    });
    named_cluster_mock(&server, id);
    pool_mock(&server, "READY", 1);
    kubeconfig_mock(&server);
    let (provisioner, _) = provisioner(&server, FakeInventory::default());
    let provisioner = Arc::new(provisioner);

    let build = tokio::spawn({
        let provisioner = Arc::clone(&provisioner);
        async move {
            provisioner
                .provision(dev_request(id, ClusterBlueprint::Dev))
                .await
        }
    });
    until_polled(&empty, 1).await;
    empty.delete();
    list_mock(&server, &["kube-1"]);

    build
        .await
        .expect("task")
        .expect("the cluster OVH made is built on");

    create.assert_hits(1);
    assert_eq!(provisioner.inventory.all(), vec![cluster_row(false)]);
}

#[tokio::test]
async fn a_creation_that_failed_and_left_nothing_behind_is_an_error() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    let list = list_mock(&server, &[]);
    let create = server.mock(|when, then| {
        when.method(POST).path(KUBE);
        then.status(503);
    });
    let (provisioner, _) = provisioner(&server, FakeInventory::default());

    let outcome = provisioner
        .provision(dev_request(id, ClusterBlueprint::Dev))
        .await;

    assert!(matches!(outcome, Err(CoreError::InternalError(_))));
    create.assert_hits(1);
    list.assert_hits(1 + ADOPT_ATTEMPTS as usize);
    assert!(provisioner.inventory.all().is_empty());
}

const NETWORKS: &str = "/cloud/project/proj/network/private";
const NETWORK_ONE: &str = "/cloud/project/proj/network/private/pn-1_3";
const SUBNETS: &str = "/cloud/project/proj/network/private/pn-1_3/subnet";
const SUBNET_ONE: &str = "/cloud/project/proj/network/private/pn-1_3/subnet/os-sub";
const GATEWAYS: &str = "/cloud/project/proj/region/GRA11/gateway";
const GATEWAY_ONE: &str = "/cloud/project/proj/region/GRA11/gateway/gw-1";
const GATEWAY_CREATE: &str =
    "/cloud/project/proj/region/GRA11/network/os-net/subnet/os-sub/gateway";
const BALANCERS: &str = "/cloud/project/proj/region/GRA11/loadbalancing/loadbalancer";

fn starter_request(id: DataPlaneId) -> ProvisionRequest {
    let mut request = dev_request(id, ClusterBlueprint::Starter);
    request.minimum.storage_gib = 10;
    request
}

fn vrack_mock(server: &MockServer, status: u16) -> Mock<'_> {
    server.mock(|when, then| {
        when.method(GET).path("/cloud/project/proj/vrack");
        then.status(status)
            .json_body(json!({"id": "pn-1", "name": "vrack", "description": ""}));
    })
}

fn networks_mock<'a>(server: &'a MockServer, vlans: &[u32]) -> Mock<'a> {
    let networks: Vec<_> = vlans
        .iter()
        .map(|vlan| json!({"id": format!("pn-1_{vlan}"), "name": format!("other-{vlan}"), "vlanId": vlan, "status": "ACTIVE", "regions": []}))
        .collect();
    server.mock(|when, then| {
        when.method(GET).path(NETWORKS);
        then.status(200).json_body(json!(networks));
    })
}

fn network_create_mock(server: &MockServer, id: DataPlaneId, vlan: u32) -> Mock<'_> {
    server.mock(|when, then| {
        when.method(POST).path(NETWORKS).json_body_partial(
            json!({"name": format!("autharie-{id}"), "regions": ["GRA11"], "vlanId": vlan})
                .to_string(),
        );
        then.status(200).json_body(json!({
            "id": format!("pn-1_{vlan}"), "name": format!("autharie-{id}"), "vlanId": vlan,
            "status": "BUILDING", "regions": []
        }));
    })
}

fn network_mock(server: &MockServer) -> Mock<'_> {
    server.mock(|when, then| {
        when.method(GET).path(NETWORK_ONE);
        then.status(200).json_body(json!({
            "id": "pn-1_3", "name": "x", "vlanId": 3, "status": "ACTIVE",
            "regions": [{"region": "GRA11", "openstackId": "os-net", "status": "ACTIVE"}]
        }));
    })
}

fn subnet_mocks(server: &MockServer) -> Mock<'_> {
    server.mock(|when, then| {
        when.method(GET).path(SUBNETS);
        then.status(200).json_body(json!([]));
    });
    server.mock(|when, then| {
        when.method(POST).path(SUBNETS).json_body_partial(
            json!({
                "region": "GRA11", "network": "10.10.0.0/24", "start": "10.10.0.10",
                "end": "10.10.0.250", "dhcp": true, "noGateway": false
            })
            .to_string(),
        );
        then.status(200).json_body(json!({
            "id": "os-sub", "cidr": "10.10.0.0/24", "gatewayIp": "10.10.0.1", "dhcpEnabled": true
        }));
    })
}

fn gateway_list_mock(server: &MockServer, id: DataPlaneId, gateways: bool) -> Mock<'_> {
    let listed = if gateways {
        json!([{
            "id": "gw-1", "name": format!("autharie-{id}"), "status": "active", "model": "s",
            "externalInformation": {"ips": [{"ip": "51.68.1.2", "subnetId": "x"}], "networkId": "ext"}
        }])
    } else {
        json!([])
    };
    server.mock(|when, then| {
        when.method(GET).path(GATEWAYS);
        then.status(200).json_body(listed);
    })
}

fn gateway_create_mock(server: &MockServer, id: DataPlaneId) -> Mock<'_> {
    server.mock(|when, then| {
        when.method(POST)
            .path(GATEWAY_CREATE)
            .json_body_partial(json!({"name": format!("autharie-{id}"), "model": "s"}).to_string());
        then.status(200)
            .json_body(json!({"id": "op-1", "action": "gateway#create", "status": "created"}));
    })
}

fn starter_create_mock(server: &MockServer, id: DataPlaneId) -> Mock<'_> {
    list_mock(server, &[]);
    server.mock(|when, then| {
        when.method(POST).path(KUBE).json_body_partial(
            json!({
                "name": format!("autharie-{id}"),
                "privateNetworkId": "os-net",
                "nodesSubnetId": "os-sub",
                "loadBalancersSubnetId": "os-sub",
                "privateNetworkConfiguration": {
                    "privateNetworkRoutingAsDefault": true,
                    "defaultVrackGateway": "10.10.0.1"
                },
                "nodepool": {
                    "flavorName": "d2-4",
                    "desiredNodes": 3,
                    "minNodes": 3,
                    "maxNodes": 3,
                    "autoscale": false
                }
            })
            .to_string(),
        );
        then.status(200)
            .json_body(json!({"id": "kube-1", "status": "INSTALLING"}));
    })
}

fn resource(kind: ResourceKind, provider_id: &str) -> ProvisionedResource {
    ProvisionedResource {
        kind,
        provider_id: provider_id.to_string(),
    }
}

fn starter_rows(released: bool) -> Vec<(ProvisionedResource, bool)> {
    vec![
        (resource(ResourceKind::PrivateNetwork, "pn-1_3"), released),
        (resource(ResourceKind::Subnet, "pn-1_3/os-sub"), released),
        (
            resource(ResourceKind::PublicGateway, "GRA11/gw-1"),
            released,
        ),
        (resource(ResourceKind::Cluster, "kube-1"), released),
    ]
}

/// @spec-ovhstarter-3 @spec-ovhstarter-4 @spec-ovhstarter-5
#[tokio::test]
async fn a_starter_build_attaches_a_network_subnet_and_gateway_before_its_cluster() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    let vrack = vrack_mock(&server, 200);
    networks_mock(&server, &[]);
    let network_create = network_create_mock(&server, id, 1);
    let network = server.mock(|when, then| {
        when.method(GET)
            .path("/cloud/project/proj/network/private/pn-1_1");
        then.status(200).json_body(json!({
            "id": "pn-1_1", "status": "ACTIVE",
            "regions": [{"region": "GRA11", "openstackId": "os-net", "status": "ACTIVE"}]
        }));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/cloud/project/proj/network/private/pn-1_1/subnet");
        then.status(200).json_body(json!([]));
    });
    let subnet_create = server.mock(|when, then| {
        when.method(POST)
            .path("/cloud/project/proj/network/private/pn-1_1/subnet")
            .json_body_partial(json!({"network": "10.10.0.0/24", "noGateway": false}).to_string());
        then.status(200)
            .json_body(json!({"id": "os-sub", "gatewayIp": "10.10.0.1"}));
    });
    let mut empty_gateways = gateway_list_mock(&server, id, false);
    let gateway_create = gateway_create_mock(&server, id);
    let create = starter_create_mock(&server, id);
    cluster_mock(&server, "READY");
    pool_mock(&server, "READY", 3);
    kubeconfig_mock(&server);
    let (inventory, gate) = FakeInventory::gated_records();
    let (provisioner, bootstrapper) = provisioner(&server, inventory.clone());
    let provisioner = Arc::new(provisioner);

    let build = tokio::spawn({
        let provisioner = Arc::clone(&provisioner);
        async move { provisioner.provision(starter_request(id)).await }
    });
    gate.reached().await;

    vrack.assert_hits(1);
    network_create.assert_hits(1);
    assert_eq!(
        network.hits(),
        0,
        "nothing waits on the network before it is recorded"
    );
    subnet_create.assert_hits(0);
    gate.open();

    until_polled(&gateway_create, 1).await;
    empty_gateways.delete();
    gateway_list_mock(&server, id, true);
    let built = build.await.expect("task").expect("a built cluster");

    create.assert_hits(1);
    subnet_create.assert_hits(1);
    assert_eq!(
        inventory.all(),
        vec![
            (resource(ResourceKind::PrivateNetwork, "pn-1_1"), false),
            (resource(ResourceKind::Subnet, "pn-1_1/os-sub"), false),
            (resource(ResourceKind::PublicGateway, "GRA11/gw-1"), false),
            (resource(ResourceKind::Cluster, "kube-1"), false),
        ]
    );
    assert_eq!(
        built.egress_address,
        Some("51.68.1.2".parse().expect("an ip"))
    );
    assert_eq!(built.gateway_address, None);
    assert_eq!(
        built.capacity,
        Capacity::new(6000, 12288, 20).expect("capacity")
    );
    assert_eq!(
        bootstrapper.calls()[0].0,
        BootstrapTarget::Platform {
            provider: Provider::Ovh,
            blueprint: ClusterBlueprint::Starter
        }
    );
}

/// @spec-ovhstarter-6
#[tokio::test]
async fn a_project_without_a_vrack_builds_nothing() {
    let server = MockServer::start();
    time_mock(&server);
    flavors_mock(&server, "available");
    vrack_mock(&server, 404);
    let networks = networks_mock(&server, &[]);
    let inventory = FakeInventory::default();
    let (provisioner, _) = provisioner(&server, inventory.clone());

    let outcome = provisioner.provision(starter_request(new_id())).await;

    let Err(CoreError::InternalError(reason)) = outcome else {
        panic!("expected a failure, got {outcome:?}");
    };
    assert!(reason.contains("vRack"), "{reason}");
    networks.assert_hits(0);
    assert!(inventory.all().is_empty());
}

/// @spec-ovhstarter-7
#[tokio::test]
async fn the_network_takes_the_lowest_free_vlan_and_the_next_on_a_conflict() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    vrack_mock(&server, 200);
    networks_mock(&server, &[1, 2]);
    let taken = server.mock(|when, then| {
        when.method(POST)
            .path(NETWORKS)
            .json_body_partial(json!({"vlanId": 3}).to_string());
        then.status(409)
            .body("vlanId 3 is already used in this vRack");
    });
    let four = network_create_mock(&server, id, 4);
    server.mock(|when, then| {
        when.method(GET)
            .path("/cloud/project/proj/network/private/pn-1_4");
        then.status(404);
    });
    let inventory = FakeInventory::default();
    let mut config = config(&server);
    config.poll_attempts = 2;
    let provisioner =
        OvhKubeProvisioner::new(config, inventory.clone(), FakeBootstrapper::default())
            .expect("client builds");
    server.mock(|when, then| {
        when.method(DELETE)
            .path("/cloud/project/proj/network/private/pn-1_4");
        then.status(404);
    });

    let _ = provisioner.provision(starter_request(id)).await;

    taken.assert_hits(1);
    four.assert_hits(1);
    assert_eq!(
        inventory.all(),
        vec![(resource(ResourceKind::PrivateNetwork, "pn-1_4"), true)]
    );
}

fn network_teardown_mocks(server: &MockServer) -> [Mock<'_>; 3] {
    let gateway = server.mock(|when, then| {
        when.method(DELETE).path(GATEWAY_ONE);
        then.status(202);
    });
    server.mock(|when, then| {
        when.method(GET).path(GATEWAY_ONE);
        then.status(404);
    });
    let subnet = server.mock(|when, then| {
        when.method(DELETE).path(SUBNET_ONE);
        then.status(200);
    });
    let network = server.mock(|when, then| {
        when.method(DELETE).path(NETWORK_ONE);
        then.status(200);
    });
    [gateway, subnet, network]
}

/// @spec-ovhstarter-8
#[tokio::test]
async fn a_starter_build_failing_at_the_cluster_releases_its_network() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    flavors_mock(&server, "available");
    vrack_mock(&server, 200);
    networks_mock(&server, &[1, 2]);
    network_create_mock(&server, id, 3);
    network_mock(&server);
    subnet_mocks(&server);
    gateway_list_mock(&server, id, true);
    list_mock(&server, &[]);
    server.mock(|when, then| {
        when.method(POST).path(KUBE);
        then.status(400).body("invalid version");
    });
    let [gateway, subnet, network] = network_teardown_mocks(&server);
    let inventory = FakeInventory::default();
    let (provisioner, _) = provisioner(&server, inventory.clone());

    let outcome = provisioner.provision(starter_request(id)).await;

    assert!(outcome.is_err());
    gateway.assert_hits(1);
    subnet.assert_hits(1);
    network.assert_hits(1);
    let mut expected = starter_rows(true);
    expected.pop();
    assert_eq!(inventory.all(), expected);
}

/// @spec-ovhstarter-9
#[tokio::test]
async fn teardown_deletes_only_this_clusters_load_balancers_before_the_cluster() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    let inventory = FakeInventory::default();
    for (row, _) in starter_rows(false) {
        inventory.seed(id, row);
    }
    let mut cluster_reads = server.mock(|when, then| {
        when.method(GET).path(KUBE_ONE);
        then.status(200)
            .json_body(json!({"id": "kube-1", "status": "READY", "region": "GRA11"}));
    });
    server.mock(|when, then| {
        when.method(GET).path(BALANCERS);
        then.status(200).json_body(json!([
            {"id": "lb-1", "name": "kube_service_kube-1_autharie_envoy", "floatingIp": {"id": "fip-1", "ip": "1.2.3.4"}},
            {"id": "lb-2", "name": "kube_service_kube-9_autharie_envoy"}
        ]));
    });
    let mine = server.mock(|when, then| {
        when.method(DELETE).path(format!("{BALANCERS}/lb-1"));
        then.status(204);
    });
    server.mock(|when, then| {
        when.method(GET).path(format!("{BALANCERS}/lb-1"));
        then.status(404);
    });
    let theirs = server.mock(|when, then| {
        when.method(DELETE).path(format!("{BALANCERS}/lb-2"));
        then.status(204);
    });
    let floating = server.mock(|when, then| {
        when.method(DELETE)
            .path("/cloud/project/proj/region/GRA11/floatingip/fip-1");
        then.status(204);
    });
    let cluster = delete_mock(&server);
    let [gateway, subnet, network] = network_teardown_mocks(&server);
    let (provisioner, _) = provisioner(&server, inventory.clone());
    let provisioner = Arc::new(provisioner);

    let teardown = tokio::spawn({
        let provisioner = Arc::clone(&provisioner);
        async move { provisioner.deprovision(&id).await }
    });
    until_polled(&cluster, 1).await;
    mine.assert_hits(1);
    floating.assert_hits(1);
    cluster_reads.delete();
    server.mock(|when, then| {
        when.method(GET).path(KUBE_ONE);
        then.status(404);
    });
    teardown.await.expect("task").expect("a teardown");

    theirs.assert_hits(0);
    cluster.assert_hits(1);
    gateway.assert_hits(1);
    subnet.assert_hits(1);
    network.assert_hits(1);
    assert_eq!(inventory.all(), starter_rows(true));
}

#[test]
fn teardown_goes_cluster_gateway_subnet_network() {
    let mut kinds = vec![
        ResourceKind::PrivateNetwork,
        ResourceKind::Cluster,
        ResourceKind::Subnet,
        ResourceKind::PublicGateway,
    ];
    kinds.sort_by_key(|kind| super::teardown_rank(*kind));

    assert_eq!(
        kinds,
        vec![
            ResourceKind::Cluster,
            ResourceKind::PublicGateway,
            ResourceKind::Subnet,
            ResourceKind::PrivateNetwork,
        ]
    );
}

/// @spec-ovhstarter-12
#[tokio::test]
async fn a_dev_teardown_never_lists_load_balancers() {
    let server = MockServer::start();
    time_mock(&server);
    let id = new_id();
    let balancers = server.mock(|when, then| {
        when.any_request().path_contains("loadbalancing");
        then.status(200).json_body(json!([]));
    });
    delete_mock(&server);
    server.mock(|when, then| {
        when.method(GET).path(KUBE_ONE);
        then.status(404);
    });
    let (provisioner, _) = provisioner(&server, seeded(id));

    provisioner.deprovision(&id).await.expect("a teardown");

    balancers.assert_hits(0);
}
