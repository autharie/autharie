use super::*;

const SERVER_TYPES: &str = "/instance/v1/zones/fr-par-1/products/servers";
const POOL: &str = "/k8s/v1/regions/fr-par/pools/pool-1";

fn mock_patch(server: &MockServer, status: u16) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(PATCH).path(POOL);
        then.status(status)
            .json_body(serde_json::json!({"id": "pool-1"}));
    })
}

/// Answers `failures` times with `status`, then lets the next mock answer.
fn mock_failures<'a>(
    server: &'a MockServer,
    path: &'static str,
    status: u16,
    failures: usize,
) -> httpmock::Mock<'a> {
    // The mocks take a plain function, so what it counts is keyed by server.
    static SEEN: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());
    fn still_failing(request: &HttpMockRequest) -> bool {
        let mut seen = SEEN.lock().expect("lock");
        match seen
            .iter_mut()
            .find(|(host, left)| *host == host_of(request) && *left > 0)
        {
            Some((_, left)) => {
                *left -= 1;
                true
            }
            None => false,
        }
    }
    let host = format!("127.0.0.1:{}", server.port());
    SEEN.lock().expect("lock").push((host, failures));
    server.mock(|when, then| {
        when.method(GET).path(path).matches(still_failing);
        then.status(status);
    })
}

fn unfinished(error: &CoreError) -> bool {
    matches!(
        error,
        CoreError::Provision(ProvisionError::ReshapeUnfinished { .. })
    )
}

#[tokio::test]
async fn a_node_type_past_the_first_page_is_found() {
    let server = mock_server().await;
    let first: serde_json::Map<String, serde_json::Value> = (0..100)
        .map(|n| {
            let kind = serde_json::json!({"hourly_price": 0.1, "ncpus": 1, "ram": GIB});
            (format!("TYPE-{n}"), kind)
        })
        .collect();
    server.mock(|when, then| {
        when.method(GET)
            .path(SERVER_TYPES)
            .query_param("per_page", "100")
            .query_param("page", "1");
        then.status(200)
            .json_body(serde_json::json!({ "servers": first }));
    });
    server.mock(|when, then| {
        when.method(GET)
            .path(SERVER_TYPES)
            .query_param("per_page", "100")
            .query_param("page", "2");
        then.status(200).json_body(serde_json::json!({
            "servers": {"PRO2-S": {"hourly_price": 0.22, "ncpus": 8, "ram": 32 * GIB}}
        }));
    });
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "PRO2-S", 1);
    mock_patch(&server, 200);
    let (harness, id) = reshape_harness(&server);

    let capacity = harness
        .provisioner
        .reshape(&id, &bigger_shape("PRO2-S"))
        .await
        .expect("reshaped");

    assert_eq!(capacity.cpu_millis(), 24_000);
}

#[tokio::test]
async fn a_read_that_fails_once_is_sent_again() {
    for status in [408, 429, 500, 503] {
        let server = mock_server().await;
        let failure = mock_failures(&server, SERVER_TYPES, status, 1);
        mock_reshape_cluster(&server);
        mock_old_pool(&server, "DEV1-M", 1);
        mock_patch(&server, 200);
        let (harness, id) = reshape_harness(&server);

        let outcome = harness
            .provisioner
            .reshape(&id, &bigger_shape("DEV1-M"))
            .await;

        assert!(outcome.is_ok(), "{status}: {outcome:?}");
        failure.assert_hits_async(1).await;
    }
}

#[tokio::test]
async fn a_read_the_provider_refuses_is_not_sent_again() {
    let server = account_server().await;
    let refusal = server.mock(|when, then| {
        when.method(GET).path(SERVER_TYPES);
        then.status(403);
    });
    let (harness, id) = reshape_harness(&server);

    let error = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-M"))
        .await
        .expect_err("refused");

    refusal.assert_hits_async(1).await;
    assert!(!unfinished(&error), "{error}");
}

#[tokio::test]
async fn a_change_is_sent_again_only_when_it_was_turned_away() {
    for (status, sent) in [(429, 4), (503, 1)] {
        let server = mock_server().await;
        mock_reshape_cluster(&server);
        mock_old_pool(&server, "DEV1-M", 1);
        let patch = mock_patch(&server, status);
        let (harness, id) = reshape_harness(&server);

        let error = harness
            .provisioner
            .reshape(&id, &bigger_shape("DEV1-M"))
            .await
            .expect_err("never accepted");

        patch.assert_hits_async(sent).await;
        assert!(unfinished(&error), "{status}: {error}");
    }
}

/// @spec-shape-19
#[tokio::test]
async fn a_resized_pool_that_is_not_ready_leaves_the_reshape_unfinished() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    server.mock(|when, then| {
        when.method(GET).path(POOL);
        then.status(200).json_body(serde_json::json!({
            "id": "pool-1", "status": "scaling", "node_type": "DEV1-M", "size": 1
        }));
    });
    let patch = mock_patch(&server, 200);
    let (harness, id) = reshape_harness(&server);

    let error = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-M"))
        .await
        .expect_err("not ready");

    patch.assert_hits_async(1).await;
    assert!(unfinished(&error), "{error}");
}

#[tokio::test]
async fn a_refused_resize_is_a_failure() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-M", 1);
    mock_patch(&server, 400);
    let (harness, id) = reshape_harness(&server);

    let error = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-M"))
        .await
        .expect_err("refused");

    assert!(!unfinished(&error), "{error}");
}

/// @spec-shape-19
#[tokio::test]
async fn an_old_pool_that_cannot_be_removed_leaves_the_reshape_unfinished() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-M", 3);
    mock_replacement_pool(&server, "ready");
    let refused = server.mock(|when, then| {
        when.method(DELETE).path(POOL);
        then.status(400);
    });
    let (harness, id) = reshape_harness(&server);

    let error = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-L"))
        .await
        .expect_err("two pools");

    refused.assert_hits_async(1).await;
    assert!(unfinished(&error), "{error}");
    assert_eq!(
        harness.inventory.all(),
        vec![
            (resource(ResourceKind::Cluster, "cl-1"), false),
            (resource(ResourceKind::NodePool, "pool-1"), false),
            (resource(ResourceKind::NodePool, "pool-2"), false),
        ]
    );
}

/// @spec-shape-19
#[tokio::test]
async fn a_leftover_pool_stays_until_the_wanted_one_is_ready() {
    let server = mock_server().await;
    mock_reshape_cluster(&server);
    mock_old_pool(&server, "DEV1-M", 3);
    server.mock(|when, then| {
        when.method(GET).path("/k8s/v1/regions/fr-par/pools/pool-2");
        then.status(200).json_body(serde_json::json!({
            "id": "pool-2", "status": "scaling", "node_type": "DEV1-L", "size": 1
        }));
    });
    server.mock(|when, then| {
        when.method(PATCH)
            .path("/k8s/v1/regions/fr-par/pools/pool-2");
        then.status(200)
            .json_body(serde_json::json!({"id": "pool-2"}));
    });
    let deletion = mock_pool_deletion(&server, "pool-1");
    let (harness, id) = reshape_harness(&server);
    harness
        .inventory
        .seed(id, resource(ResourceKind::NodePool, "pool-2"));

    let error = harness
        .provisioner
        .reshape(&id, &bigger_shape("DEV1-L"))
        .await
        .expect_err("not ready");

    assert!(unfinished(&error), "{error}");
    deletion.assert_hits_async(0).await;
}
