use super::*;

static ATTEMPTED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn record_attempt(request: &HttpMockRequest) -> bool {
    if request.method == "POST" {
        ATTEMPTED
            .lock()
            .expect("attempts lock")
            .push((host_of(request), request.path.clone()));
    }
    false
}

fn attempted(request: &HttpMockRequest) -> bool {
    let host = host_of(request);
    ATTEMPTED
        .lock()
        .expect("attempts lock")
        .iter()
        .any(|(seen, path)| *seen == host && *path == request.path)
}

fn not_attempted_yet(request: &HttpMockRequest) -> bool {
    !attempted(request)
}

async fn attempts_server() -> MockServer {
    let server = account_server().await;
    let port = format!(":{}", server.address().port());
    ATTEMPTED
        .lock()
        .expect("attempts lock")
        .retain(|(host, _)| !host.ends_with(&port));
    server.mock(|when, then| {
        when.matches(record_attempt);
        then.status(500);
    });
    server
}

/// A creation that answers 504 although the provider created the resource: the
/// listing is empty before the call and holds `item` after it.
fn mock_unanswered_creation<'a>(
    server: &'a MockServer,
    path: &str,
    key: &str,
    item: serde_json::Value,
) -> httpmock::Mock<'a> {
    server.mock(|when, then| {
        when.method(GET).path(path).matches(not_attempted_yet);
        then.status(200).json_body(serde_json::json!({ key: [] }));
    });
    server.mock(|when, then| {
        when.method(GET).path(path).matches(attempted);
        then.status(200)
            .json_body(serde_json::json!({ key: [item] }));
    });
    server.mock(|when, then| {
        when.method(POST).path(path);
        then.status(504);
    })
}

fn ours(id: &DataPlaneId, provider_id: &str) -> serde_json::Value {
    serde_json::json!({"id": provider_id, "tags": ["autharie", format!("data-plane-{id}")]})
}

fn someone_elses(provider_id: &str) -> serde_json::Value {
    ours(&DataPlaneId(Uuid::new_v4()), provider_id)
}

const NETWORKS: &str = "/vpc/v2/regions/fr-par/private-networks";
const CLUSTERS: &str = "/k8s/v1/regions/fr-par/clusters";
const POOLS: &str = "/k8s/v1/regions/fr-par/clusters/cl-1/pools";

/// @spec-adopt-1
#[tokio::test]
async fn a_creation_that_went_unanswered_is_adopted_and_not_repeated() {
    let server = attempts_server().await;
    let harness = harness(&server, None);
    let id = harness.data_plane_id;
    let creations = [
        mock_unanswered_creation(&server, NETWORKS, "private_networks", ours(&id, "pn-1")),
        mock_unanswered_creation(&server, CLUSTERS, "clusters", ours(&id, "cl-1")),
        mock_unanswered_creation(&server, POOLS, "pools", ours(&id, "pool-1")),
    ];
    mock_creation(&server);
    mock_ready(&server);

    harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect("provision");

    for creation in &creations {
        creation.assert_hits_async(1).await;
    }
    assert_eq!(
        harness.inventory.all(),
        vec![
            (resource(ResourceKind::PrivateNetwork, "pn-1"), false),
            (resource(ResourceKind::Cluster, "cl-1"), false),
            (resource(ResourceKind::NodePool, "pool-1"), false),
        ]
    );
}

/// @spec-adopt-2
#[tokio::test]
async fn a_build_that_starts_again_continues_with_what_the_first_one_created() {
    let server = account_server().await;
    let harness = harness(&server, None);
    let id = harness.data_plane_id;
    mock_listing(
        &server,
        NETWORKS,
        "private_networks",
        serde_json::json!([someone_elses("pn-9"), ours(&id, "pn-1")]),
    );
    let mut leaving = ours(&id, "cl-0");
    leaving["status"] = "deleting".into();
    mock_listing(
        &server,
        CLUSTERS,
        "clusters",
        serde_json::json!([leaving, ours(&id, "cl-1")]),
    );
    mock_empty_listings(&server, &["private_networks", "clusters"]);
    let creations = [NETWORKS, CLUSTERS].map(|path| {
        server.mock(|when, then| {
            when.method(POST).path(path);
            then.status(500);
        })
    });
    mock_creation(&server);
    mock_pool_creation(&server);
    mock_ready(&server);

    harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect("provision");

    for creation in &creations {
        creation.assert_hits_async(0).await;
    }
    assert_eq!(
        harness.inventory.all(),
        vec![
            (resource(ResourceKind::PrivateNetwork, "pn-1"), false),
            (resource(ResourceKind::Cluster, "cl-1"), false),
            (resource(ResourceKind::NodePool, "pool-1"), false),
        ]
    );
}

/// @spec-adopt-3
#[tokio::test]
async fn a_creation_that_failed_and_left_nothing_fails_the_build_after_a_few_looks() {
    let server = account_server().await;
    let harness = harness(&server, None);
    let listing = mock_listing(
        &server,
        NETWORKS,
        "private_networks",
        serde_json::json!([someone_elses("pn-9")]),
    );
    mock_empty_listings(&server, &["private_networks"]);
    let creation = server.mock(|when, then| {
        when.method(POST).path(NETWORKS);
        then.status(504);
    });
    let deletion = server.mock(|when, then| {
        when.method(DELETE);
        then.status(204);
    });
    mock_creation(&server);

    harness
        .provisioner
        .provision(harness.request(profile("kapsule-dedicated-4", "PRO2-S")))
        .await
        .expect_err("no network");

    creation.assert_hits_async(1).await;
    listing.assert_hits_async(1 + 4 + 1).await;
    deletion.assert_hits_async(0).await;
    assert!(harness.inventory.all().is_empty());
}

/// @spec-adopt-4
#[tokio::test]
async fn an_adopted_security_group_only_gets_the_ports_it_misses() {
    let server = account_server().await;
    let harness = platform_harness(&server, None, None);
    mock_listing(
        &server,
        "/instance/v1/zones/fr-par-1/security_groups",
        "security_groups",
        serde_json::json!([ours(&harness.data_plane_id, "sg-1")]),
    );
    server.mock(|when, then| {
        when.method(GET)
            .path("/instance/v1/zones/fr-par-1/security_groups/sg-1/rules");
        then.status(200).json_body(serde_json::json!({"rules": [
            {"direction": "inbound", "action": "accept", "protocol": "TCP", "dest_port_from": 80},
            {"direction": "outbound", "action": "accept", "protocol": "TCP", "dest_port_from": 443}
        ]}));
    });
    mock_empty_listings(&server, &["security_groups"]);
    mock_platform_catalog(&server);
    let mocks = mock_dev_creation(&server);
    mock_dev_pool(&server);
    mock_platform_ready(&server);

    harness
        .provisioner
        .provision(harness.platform_request(ClusterBlueprint::Dev))
        .await
        .expect("provision");

    mocks.security_group.assert_hits_async(0).await;
    mocks.rules[0].assert_hits_async(0).await;
    mocks.rules[1].assert_hits_async(1).await;
}

/// @spec-adopt-5
#[tokio::test]
async fn a_teardown_deletes_what_the_inventory_never_held() {
    let server = account_server().await;
    let id = DataPlaneId(Uuid::new_v4());
    let harness = platform_harness(&server, Some(launch_data_plane(id)), None);
    for (path, key, mine, theirs) in [
        (NETWORKS.to_string(), "private_networks", "pn-1", "pn-9"),
        (CLUSTERS.to_string(), "clusters", "cl-1", "cl-9"),
        (format!("{ZONE}/ips"), "ips", "ip-1", "ip-9"),
        (format!("{ZONE}/gateways"), "gateways", "gw-1", "gw-9"),
    ] {
        mock_listing(
            &server,
            &path,
            key,
            serde_json::json!([someone_elses(theirs), ours(&id, mine)]),
        );
    }
    mock_listing(
        &server,
        &format!("{ZONE}/gateway-networks"),
        "gateway_networks",
        serde_json::json!([
            {"id": "gn-9", "gateway_id": "gw-9"},
            {"id": "gn-1", "gateway_id": "gw-1"}
        ]),
    );
    mock_empty_listings(
        &server,
        &[
            "private_networks",
            "clusters",
            "ips",
            "gateways",
            "gateway_networks",
        ],
    );
    let [_, deletions @ ..] = mock_platform_deletions(&server);
    let foreign = server.mock(|when, then| {
        when.method(DELETE);
        then.status(500);
    });

    harness.provisioner.deprovision(&id).await.expect("release");

    for deletion in &deletions {
        deletion.assert_hits_async(1).await;
    }
    foreign.assert_hits_async(0).await;
    assert_eq!(harness.inventory.released_in_order(), teardown_order()[1..]);
}

/// @spec-adopt-6
#[tokio::test]
async fn an_unrecorded_resource_that_cannot_be_deleted_stays_in_the_inventory() {
    let server = account_server().await;
    let id = DataPlaneId(Uuid::new_v4());
    let harness = harness(
        &server,
        Some(customer_data_plane(id, CloudCredentialId(Uuid::new_v4()))),
    );
    mock_listing(
        &server,
        NETWORKS,
        "private_networks",
        serde_json::json!([ours(&id, "pn-1")]),
    );
    mock_empty_listings(&server, &["private_networks"]);
    server.mock(|when, then| {
        when.method(DELETE);
        then.status(503);
    });

    harness
        .provisioner
        .deprovision(&id)
        .await
        .expect_err("the deletion failed");

    assert_eq!(
        harness.inventory.all(),
        vec![(resource(ResourceKind::PrivateNetwork, "pn-1"), false)]
    );
}

/// @spec-adopt-7
#[tokio::test]
async fn an_empty_inventory_ends_only_when_the_account_cannot_be_searched_for_good() {
    for (status, kind, ends) in [(403, "permissions_denied", true), (500, "internal", false)] {
        let server = account_server().await;
        server.mock(|when, then| {
            when.method(GET);
            then.status(status)
                .json_body(serde_json::json!({"type": kind, "message": "no"}));
        });
        let id = DataPlaneId(Uuid::new_v4());
        let harness = harness(
            &server,
            Some(customer_data_plane(id, CloudCredentialId(Uuid::new_v4()))),
        );

        let outcome = harness.provisioner.deprovision(&id).await;

        assert_eq!(outcome.is_ok(), ends, "{status}: {outcome:?}");
    }
}

/// @spec-adopt-8
#[tokio::test]
async fn a_reshape_removes_a_node_pool_that_was_never_recorded() {
    let server = account_server().await;
    let (harness, id) = reshape_harness(&server);
    mock_listing(
        &server,
        POOLS,
        "pools",
        serde_json::json!([
            ours(&id, "pool-1"),
            ours(&id, "pool-0"),
            someone_elses("pool-9")
        ]),
    );
    mock_empty_listings(&server, &["pools"]);
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-L", 1);
    let deletion = mock_pool_deletion(&server, "pool-0");
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/pools/pool-0");
        then.status(404).json_body(not_found());
    });
    server.mock(|when, then| {
        when.method(PATCH)
            .path("/k8s/v1/regions/fr-par/pools/pool-1");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-1"}));
    });

    harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-L"))
        .await
        .expect("reshaped");

    deletion.assert_hits_async(1).await;
    assert_eq!(
        harness.inventory.released_in_order(),
        vec![resource(ResourceKind::NodePool, "pool-0")]
    );
}
