use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::platform::locations::{
        list_locations_handler, remove_location_handler, set_location_handler,
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::AutharieService;
use axum::{
    Extension, Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use axum_extra::routing::RouterExt;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

async fn pool() -> Option<PgPool> {
    let url = std::env::var("DATABASE_URL")
        .ok()
        .filter(|url| !url.is_empty());

    let Some(url) = url else {
        assert!(
            std::env::var("REQUIRE_DATABASE_URL").is_err(),
            "REQUIRE_DATABASE_URL is set but DATABASE_URL is not"
        );
        eprintln!("skipped: DATABASE_URL is not set");
        return None;
    };

    Some(
        PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect(&url)
            .await
            .expect("DATABASE_URL is set but the database is unreachable"),
    )
}

struct Person {
    id: Uuid,
    operator: bool,
}

impl Person {
    async fn seed(pool: &PgPool, operator: bool) -> Self {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'capacity', $3)")
            .bind(id)
            .bind(format!("{id}@capacity-api.test"))
            .bind(id.to_string())
            .execute(pool)
            .await
            .expect("a user");

        Self { id, operator }
    }

    fn identity(&self) -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: self.id.to_string(),
            username: "capacity".to_string(),
            email: None,
            name: None,
            roles: if self.operator {
                vec!["autharie-operator".to_string()]
            } else {
                vec![]
            },
        })
    }

    async fn forget(&self, pool: &PgPool) {
        sqlx::query("DELETE FROM fleet_audit_log WHERE actor_subject = $1")
            .bind(self.id.to_string())
            .execute(pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(self.id)
            .execute(pool)
            .await
            .expect("cleanup");
    }
}

fn app(pool: &PgPool, person: &Person) -> Router {
    Router::new()
        .typed_get(list_locations_handler)
        .typed_put(set_location_handler)
        .typed_delete(remove_location_handler)
        .layer(Extension(person.identity()))
        .with_state(AppState {
            args: Arc::new(Args::default()),
            service: AutharieService::new(pool.clone()),
            certificate_source: None,
            quickwit_search: None,
            quickwit_traces: None,
            billing: None,
            support: None,
            dataplane_releases: None,
            dump_store: None,
        })
}

async fn call(app: &Router, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(match body {
            Some(body) => Body::from(body.to_string()),
            None => Body::empty(),
        })
        .expect("a request");

    let response = app.clone().oneshot(request).await.expect("a response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);

    (status, value)
}

fn uri_of(region: &str) -> String {
    format!("/platform/locations/scaleway/{region}")
}

async fn a_cluster_in(pool: &PgPool, region: &str, status: &str) {
    sqlx::query(
        "INSERT INTO data_planes \
         (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
          capacity_storage_gib, created_at, updated_at, blueprint, node_type, \
          min_nodes, max_nodes, volume_gib) \
         VALUES ($1, 'shared', $2, $3, 1, 1, 1, now(), now(), 'launch', 'DEV1-M', 1, 1, 20)",
    )
    .bind(Uuid::new_v4())
    .bind(region)
    .bind(status)
    .execute(pool)
    .await
    .expect("a built plane");
}

async fn forget(pool: &PgPool, region: &str, people: &[&Person]) {
    sqlx::query("DELETE FROM data_planes WHERE region = $1")
        .bind(region)
        .execute(pool)
        .await
        .expect("cleanup");
    sqlx::query("DELETE FROM platform_locations WHERE region = $1")
        .bind(region)
        .execute(pool)
        .await
        .expect("cleanup");
    for person in people {
        person.forget(pool).await;
    }
}

/// @spec-capacity-6
#[tokio::test]
async fn an_admin_caps_a_location_and_it_is_stored_audited_and_listed() {
    let Some(pool) = pool().await else {
        return;
    };
    let region = format!("capacity-api-{}", Uuid::new_v4());
    let operator = Person::seed(&pool, true).await;
    let app = app(&pool, &operator);
    a_cluster_in(&pool, &region, "provisioning").await;

    let (status, set) = call(
        &app,
        Method::PUT,
        &uri_of(&region),
        Some(json!({ "open": true, "max_clusters": 20 })),
    )
    .await;
    let (_, listed) = call(&app, Method::GET, "/platform/locations", None).await;
    let trail: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM fleet_audit_log \
         WHERE actor_subject = $1 AND target_location = $2 AND action = 'location.set'",
    )
    .bind(operator.id.to_string())
    .bind(format!("scaleway/{region}"))
    .fetch_one(&pool)
    .await
    .expect("the trail");
    forget(&pool, &region, &[&operator]).await;

    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["data"]["max_clusters"], 20);
    let ours = listed["data"]
        .as_array()
        .expect("a list")
        .iter()
        .find(|location| location["region"] == region.as_str())
        .expect("the location is listed");
    assert_eq!(ours["max_clusters"], 20, "{ours}");
    assert_eq!(ours["open"], true, "{ours}");
    assert_eq!(ours["clusters_in_use"], 1, "{ours}");
    assert_eq!(trail, 1, "the change is in the fleet trail");
}

/// @spec-capacity-6
#[tokio::test]
async fn a_caller_without_the_platform_right_is_refused_everywhere() {
    let Some(pool) = pool().await else {
        return;
    };
    let region = format!("capacity-api-{}", Uuid::new_v4());
    let nobody = Person::seed(&pool, false).await;
    let app = app(&pool, &nobody);

    let (put, _) = call(
        &app,
        Method::PUT,
        &uri_of(&region),
        Some(json!({ "open": true, "max_clusters": 20 })),
    )
    .await;
    let (get, _) = call(&app, Method::GET, "/platform/locations", None).await;
    let (delete, _) = call(&app, Method::DELETE, &uri_of(&region), None).await;
    let stored: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM platform_locations WHERE region = $1")
            .bind(&region)
            .fetch_one(&pool)
            .await
            .expect("counted");
    forget(&pool, &region, &[&nobody]).await;

    assert_eq!(put, StatusCode::FORBIDDEN);
    assert_eq!(get, StatusCode::FORBIDDEN);
    assert_eq!(delete, StatusCode::FORBIDDEN);
    assert_eq!(stored, 0);
}

/// @spec-capacity-6
#[tokio::test]
async fn a_cap_below_the_clusters_in_use_is_accepted() {
    let Some(pool) = pool().await else {
        return;
    };
    let region = format!("capacity-api-{}", Uuid::new_v4());
    let operator = Person::seed(&pool, true).await;
    let app = app(&pool, &operator);
    a_cluster_in(&pool, &region, "provisioning").await;
    a_cluster_in(&pool, &region, "provisioning").await;

    let (status, set) = call(
        &app,
        Method::PUT,
        &uri_of(&region),
        Some(json!({ "open": true, "max_clusters": 1 })),
    )
    .await;
    forget(&pool, &region, &[&operator]).await;

    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["data"]["clusters_in_use"], 2);
}

/// @spec-capacity-7
#[tokio::test]
async fn a_location_with_a_cluster_in_use_is_kept_and_an_empty_one_is_removed() {
    let Some(pool) = pool().await else {
        return;
    };
    let region = format!("capacity-api-{}", Uuid::new_v4());
    let operator = Person::seed(&pool, true).await;
    let app = app(&pool, &operator);
    call(
        &app,
        Method::PUT,
        &uri_of(&region),
        Some(json!({ "open": true, "max_clusters": null })),
    )
    .await;
    a_cluster_in(&pool, &region, "provisioning").await;

    let (busy, refused) = call(&app, Method::DELETE, &uri_of(&region), None).await;
    sqlx::query("DELETE FROM data_planes WHERE region = $1")
        .bind(&region)
        .execute(&pool)
        .await
        .expect("the cluster is gone");
    let (empty, _) = call(&app, Method::DELETE, &uri_of(&region), None).await;
    let (missing, _) = call(&app, Method::DELETE, &uri_of(&region), None).await;
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM platform_locations WHERE region = $1")
        .bind(&region)
        .fetch_one(&pool)
        .await
        .expect("counted");
    forget(&pool, &region, &[&operator]).await;

    assert_eq!(busy, StatusCode::CONFLICT, "{refused}");
    assert_eq!(empty, StatusCode::NO_CONTENT);
    assert_eq!(missing, StatusCode::NOT_FOUND);
    assert_eq!(left, 0);
}
