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
        flavor: "d2-4".to_string(),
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

#[tokio::test]
async fn a_starter_blueprint_is_refused_without_a_call() {
    let server = MockServer::start();
    let anything = server.mock(|when, then| {
        when.any_request();
        then.status(200);
    });
    let (provisioner, _) = provisioner(&server, FakeInventory::default());

    let outcome = provisioner
        .provision(dev_request(new_id(), ClusterBlueprint::Starter))
        .await;

    assert!(matches!(
        outcome,
        Err(CoreError::ProvisioningUnavailable { .. })
    ));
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
