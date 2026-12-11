use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::deployments::auth_pages::{
        delete_auth_page_handler, list_auth_pages_handler, put_auth_page_handler,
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

const VIEW_INSTANCES: i64 = 1 << 2;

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

struct Env {
    pool: PgPool,
    organisation: Uuid,
    owner: Uuid,
    viewer: Uuid,
    stranger: Uuid,
    dataplane: Uuid,
    deployment: Uuid,
}

impl Env {
    async fn new(pool: PgPool) -> Self {
        let env = Self {
            pool,
            organisation: Uuid::new_v4(),
            owner: Uuid::new_v4(),
            viewer: Uuid::new_v4(),
            stranger: Uuid::new_v4(),
            dataplane: Uuid::new_v4(),
            deployment: Uuid::new_v4(),
        };
        let tag = format!("ap-{}", env.organisation);

        for user in [env.owner, env.viewer, env.stranger] {
            sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'ap', $3)")
                .bind(user)
                .bind(format!("{user}@auth-pages-api.test"))
                .bind(user.to_string())
                .execute(&env.pool)
                .await
                .expect("a user");
        }
        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, $2, $2, $3, 'active', 'starter', 5, 5, 5, now(), now())",
        )
        .bind(env.organisation)
        .bind(&tag)
        .bind(env.owner)
        .execute(&env.pool)
        .await
        .expect("an organisation");
        sqlx::query(
            "INSERT INTO data_planes \
             (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
              capacity_storage_gib, created_at, updated_at, herald_client_id, herald_subject) \
             VALUES ($1, 'shared', $2, 'active', 8000, 16384, 200, now(), now(), $3, $3)",
        )
        .bind(env.dataplane)
        .bind(&tag)
        .bind(format!("herald-{}", Uuid::new_v4()))
        .execute(&env.pool)
        .await
        .expect("a data plane");
        sqlx::query(
            "INSERT INTO deployments \
             (id, organisation_id, dataplane_id, name, kind, status, namespace, version, \
              cpu_millis, memory_mib, storage_gib, created_by, created_at, updated_at, hostname_slug) \
             VALUES ($1, $2, $3, 'auth', 'ferriskey', 'failed', $4, '26.0.0', \
                     500, 1024, 1, $5, now(), now(), $4)",
        )
        .bind(env.deployment)
        .bind(env.organisation)
        .bind(env.dataplane)
        .bind(&tag)
        .bind(env.owner)
        .execute(&env.pool)
        .await
        .expect("a deployment");

        env.grant_viewer().await;
        env
    }

    async fn grant_viewer(&self) {
        let member = Uuid::new_v4();
        let role = Uuid::new_v4();
        sqlx::query("INSERT INTO members (id, user_id, organisation_id) VALUES ($1, $2, $3)")
            .bind(member)
            .bind(self.viewer)
            .bind(self.organisation)
            .execute(&self.pool)
            .await
            .expect("a member");
        sqlx::query(
            "INSERT INTO roles (id, name, permissions, organisation_id) VALUES ($1, 'viewer', $2, $3)",
        )
        .bind(role)
        .bind(VIEW_INSTANCES)
        .bind(self.organisation)
        .execute(&self.pool)
        .await
        .expect("a role");
        sqlx::query("INSERT INTO member_roles (member_id, role_id) VALUES ($1, $2)")
            .bind(member)
            .bind(role)
            .execute(&self.pool)
            .await
            .expect("a grant");
    }

    async fn forget(&self) {
        for (statement, id) in [
            ("DELETE FROM deployments WHERE id = $1", self.deployment),
            ("DELETE FROM data_planes WHERE id = $1", self.dataplane),
            ("DELETE FROM organisations WHERE id = $1", self.organisation),
            ("DELETE FROM users WHERE id = $1", self.owner),
            ("DELETE FROM users WHERE id = $1", self.viewer),
            ("DELETE FROM users WHERE id = $1", self.stranger),
        ] {
            sqlx::query(statement)
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
    }

    fn app(&self, identity: Identity) -> Router {
        Router::new()
            .typed_get(list_auth_pages_handler)
            .typed_put(put_auth_page_handler)
            .typed_delete(delete_auth_page_handler)
            .layer(Extension(identity))
            .with_state(AppState {
                args: Arc::new(Args::default()),
                service: AutharieService::new(self.pool.clone()),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                support: None,
                dataplane_releases: None,
                dump_store: None,
            })
    }

    fn owner_app(&self) -> Router {
        self.app(user(self.owner))
    }

    fn pages(&self, realm: &str) -> String {
        format!(
            "/organisations/{}/deployments/{}/branding/{realm}/pages",
            self.organisation, self.deployment
        )
    }

    async fn put(&self, realm: &str, page_type: &str, body: Value) -> (StatusCode, Value) {
        call(
            &self.owner_app(),
            Method::PUT,
            &format!("{}/{page_type}", self.pages(realm)),
            Some(body.to_string()),
        )
        .await
    }

    async fn listed(&self, realm: &str) -> Vec<Value> {
        let (status, listed) = call(&self.owner_app(), Method::GET, &self.pages(realm), None).await;
        assert_eq!(status, StatusCode::OK, "{listed}");

        listed["data"].as_array().expect("a list").clone()
    }
}

fn user(sub: Uuid) -> Identity {
    Identity::User(User {
        id: sub.to_string(),
        username: "ap".to_string(),
        email: None,
        name: None,
        roles: vec![],
        scopes: vec![],
        act: None,
    })
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    body: Option<String>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, Body::from))
        .expect("a request");

    let response = app.clone().oneshot(request).await.expect("a response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");

    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn document(text: &str) -> Value {
    json!({
        "va": "center",
        "tree": [{
            "id": "title",
            "type": "heading",
            "content": text,
            "p": { "level": 1, "href": "https://ok" }
        }]
    })
}

#[tokio::test]
async fn a_saved_page_comes_back_as_the_same_json_and_versions_count() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let (status, created) = env
        .put("master", "login", json!({ "document": document("one") }))
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["data"]["page_type"], "login");
    assert_eq!(created["data"]["version"], 1);
    assert_eq!(created["data"]["document"], document("one"));
    assert!(created["data"]["updated_at"].is_string());

    let (status, saved) = env
        .put(
            "master",
            "login",
            json!({ "document": document("two"), "version": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["data"]["version"], 2);

    let listed = env.listed("master").await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["document"], document("two"));
    assert_eq!(listed[0]["version"], 2);

    env.forget().await;
}

#[tokio::test]
async fn a_stale_missing_or_unexpected_version_is_a_409() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let (status, _) = env
        .put(
            "master",
            "login",
            json!({ "document": document("x"), "version": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _) = env
        .put("master", "login", json!({ "document": document("x") }))
        .await;
    assert_eq!(status, StatusCode::OK);

    for body in [
        json!({ "document": document("y") }),
        json!({ "document": document("y"), "version": 5 }),
        json!({ "document": document("y"), "version": 0 }),
    ] {
        let (status, _) = env.put("master", "login", body.clone()).await;
        let expected = if body["version"] == 0 {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::CONFLICT
        };
        assert_eq!(status, expected, "{body}");
    }
    assert_eq!(env.listed("master").await[0]["version"], 1);

    env.forget().await;
}

#[tokio::test]
async fn an_invalid_request_is_a_400_that_names_the_field() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let mut bad_href = document("x");
    bad_href["tree"][0]["p"]["href"] = json!("javascript:alert(1)");
    let (status, error) = env
        .put("master", "login", json!({ "document": bad_href }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        error
            .to_string()
            .contains("tree[0].p.href is not an https URL or a path"),
        "{error}"
    );

    let (status, _) = env
        .put("master", "nope", json!({ "document": document("x") }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = env
        .put("bad%20realm", "login", json!({ "document": document("x") }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = env
        .put(
            "master",
            "login",
            json!({ "document": document("x"), "x": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = call(
        &env.owner_app(),
        Method::PUT,
        &format!("{}/login", env.pages("master")),
        Some("{not json".to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = call(
        &env.owner_app(),
        Method::DELETE,
        &format!("{}/nope", env.pages("master")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let huge = format!(
        r#"{{"document":{{"va":"top","tree":[]}},"pad":"{}"}}"#,
        "a".repeat(128 * 1024)
    );
    let (status, error) = call(
        &env.owner_app(),
        Method::PUT,
        &format!("{}/login", env.pages("master")),
        Some(huge),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(error.to_string().contains("128 KiB"), "{error}");
    assert!(env.listed("master").await.is_empty());

    env.forget().await;
}

#[tokio::test]
async fn a_delete_removes_the_page_and_twice_is_a_204() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    env.put("master", "login", json!({ "document": document("x") }))
        .await;
    let uri = format!("{}/login", env.pages("master"));

    let (first, _) = call(&env.owner_app(), Method::DELETE, &uri, None).await;
    let (second, _) = call(&env.owner_app(), Method::DELETE, &uri, None).await;

    assert_eq!(first, StatusCode::NO_CONTENT);
    assert_eq!(second, StatusCode::NO_CONTENT);
    assert!(env.listed("master").await.is_empty());

    env.forget().await;
}

#[tokio::test]
async fn pages_are_separate_per_realm() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    env.put("master", "login", json!({ "document": document("m") }))
        .await;
    env.put("other", "totp", json!({ "document": document("o") }))
        .await;

    let master = env.listed("master").await;
    let other = env.listed("other").await;

    assert_eq!(master.len(), 1);
    assert_eq!(master[0]["page_type"], "login");
    assert_eq!(other.len(), 1);
    assert_eq!(other[0]["page_type"], "totp");

    env.forget().await;
}

#[tokio::test]
async fn permissions_and_ownership_are_checked() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let body = json!({ "document": document("x") }).to_string();
    let uri = format!("{}/login", env.pages("master"));
    let viewer = env.app(user(env.viewer));
    let stranger = env.app(user(env.stranger));

    let (read, _) = call(&viewer, Method::GET, &env.pages("master"), None).await;
    let (write, _) = call(&viewer, Method::PUT, &uri, Some(body.clone())).await;
    let (remove, _) = call(&viewer, Method::DELETE, &uri, None).await;
    assert_eq!(read, StatusCode::OK);
    assert_eq!(write, StatusCode::FORBIDDEN);
    assert_eq!(remove, StatusCode::FORBIDDEN);

    let (read, _) = call(&stranger, Method::GET, &env.pages("master"), None).await;
    let (write, _) = call(&stranger, Method::PUT, &uri, Some(body.clone())).await;
    assert_eq!(read, StatusCode::FORBIDDEN);
    assert_eq!(write, StatusCode::FORBIDDEN);

    let foreign = format!(
        "/organisations/{}/deployments/{}/branding/master/pages",
        env.organisation,
        Uuid::new_v4()
    );
    let (read, _) = call(&env.owner_app(), Method::GET, &foreign, None).await;
    let (write, _) = call(
        &env.owner_app(),
        Method::PUT,
        &format!("{foreign}/login"),
        Some(body),
    )
    .await;
    let (remove, _) = call(
        &env.owner_app(),
        Method::DELETE,
        &format!("{foreign}/login"),
        None,
    )
    .await;
    assert_eq!(read, StatusCode::NOT_FOUND);
    assert_eq!(write, StatusCode::NOT_FOUND);
    assert_eq!(remove, StatusCode::NOT_FOUND);

    env.forget().await;
}
