use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::{
        deployments::portal_images::{
            PORTAL_IMAGE_BODY_LIMIT, delete_portal_image_handler, list_portal_images_handler,
            upload_portal_image_handler,
        },
        portal_images::portal_image_handler,
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::{AutharieService, MemoryPortalImages, PortalImages};
use axum::{
    Extension, Router,
    body::Body,
    extract::DefaultBodyLimit,
    http::{HeaderMap, Method, Request, StatusCode},
};
use axum_extra::routing::RouterExt;
use serde_json::Value;
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;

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

const CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

const VIEW_INSTANCES: i64 = 1 << 2;

struct Env {
    pool: PgPool,
    organisation: Uuid,
    owner: Uuid,
    viewer: Uuid,
    stranger: Uuid,
    dataplane: Uuid,
    deployment: Uuid,
    other_deployment: Uuid,
    images: MemoryPortalImages,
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
            other_deployment: Uuid::new_v4(),
            images: MemoryPortalImages::default(),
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
        for (deployment, slug) in [
            (env.deployment, tag.clone()),
            (env.other_deployment, format!("{tag}-other")),
        ] {
            sqlx::query(
                "INSERT INTO deployments \
                 (id, organisation_id, dataplane_id, name, kind, status, namespace, version, \
                  cpu_millis, memory_mib, storage_gib, created_by, created_at, updated_at, hostname_slug) \
                 VALUES ($1, $2, $3, $4, 'ferriskey', 'failed', $4, '26.0.0', \
                         500, 1024, 1, $5, now(), now(), $4)",
            )
            .bind(deployment)
            .bind(env.organisation)
            .bind(env.dataplane)
            .bind(&slug)
            .bind(env.owner)
            .execute(&env.pool)
            .await
            .expect("a deployment");
        }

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
            (
                "DELETE FROM deployments WHERE id = $1",
                self.other_deployment,
            ),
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

    fn app_state(&self) -> AppState {
        AppState {
            args: Arc::new(Args::default()),
            service: AutharieService::new(self.pool.clone())
                .with_portal_images(PortalImages::Memory(self.images.clone())),
            certificate_source: None,
            quickwit_search: None,
            quickwit_traces: None,
            billing: None,
            support: None,
            dataplane_releases: None,
            dump_store: None,
        }
    }

    fn app(&self, identity: Identity) -> Router {
        Router::new()
            .typed_post(upload_portal_image_handler)
            .layer(DefaultBodyLimit::max(PORTAL_IMAGE_BODY_LIMIT))
            .typed_get(list_portal_images_handler)
            .typed_delete(delete_portal_image_handler)
            .layer(Extension(identity))
            .merge(Router::new().typed_get(portal_image_handler))
            .with_state(self.app_state())
    }

    fn owner_app(&self) -> Router {
        self.app(user(self.owner))
    }

    fn collection(&self, deployment: Uuid) -> String {
        format!(
            "/organisations/{}/deployments/{deployment}/portal-images",
            self.organisation
        )
    }

    async fn upload_to(&self, deployment: Uuid, bytes: Vec<u8>) -> Reply {
        call(
            &self.owner_app(),
            Method::POST,
            &self.collection(deployment),
            bytes,
        )
        .await
    }

    async fn upload(&self, bytes: Vec<u8>) -> Reply {
        self.upload_to(self.deployment, bytes).await
    }

    async fn listed(&self, deployment: Uuid) -> Vec<Value> {
        let reply = call(
            &self.owner_app(),
            Method::GET,
            &self.collection(deployment),
            Vec::new(),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());

        reply.json()["data"].as_array().expect("a list").clone()
    }
}

fn user(sub: Uuid) -> Identity {
    Identity::User(User {
        id: sub.to_string(),
        username: "pi".to_string(),
        email: None,
        name: None,
        roles: vec![],
        scopes: vec![],
        act: None,
    })
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }
}

async fn call(app: &Router, method: Method, uri: &str, body: Vec<u8>) -> Reply {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "api.test")
        .header("content-type", "application/octet-stream")
        .body(Body::from(body))
        .expect("a request");

    let response = app.clone().oneshot(request).await.expect("a response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body")
        .to_vec();

    Reply {
        status,
        headers,
        body,
    }
}

fn png(length: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.resize(length.max(bytes.len()), 7);
    bytes
}

fn path_of(url: &str) -> &str {
    url.strip_prefix("http://api.test")
        .expect("an absolute url on the host asked")
}

#[tokio::test]
async fn an_uploaded_png_is_read_back_at_its_url_without_a_token() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let bytes = png(300);

    let created = env.upload(bytes.clone()).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.json());
    let created = created.json();
    let url = created["url"].as_str().expect("a url").to_string();
    assert!(url.starts_with("http://api.test/portal-images/"), "{url}");
    assert_eq!(url.len(), "http://api.test/portal-images/".len() + 32);
    assert_eq!(created["content_type"], "image/png");
    assert_eq!(created["size_bytes"], 300);
    assert!(created["id"].is_string());
    assert!(created["created_at"].is_string());
    assert!(!url.contains(created["id"].as_str().unwrap()));

    let public = Router::new()
        .typed_get(portal_image_handler)
        .with_state(env.app_state());
    let read = call(&public, Method::GET, path_of(&url), Vec::new()).await;

    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.body, bytes);
    assert_eq!(read.header("content-type"), "image/png");
    assert_eq!(
        read.header("cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(read.header("x-content-type-options"), "nosniff");
    assert_eq!(read.header("content-security-policy"), CSP);
    assert_eq!(env.images.keys().len(), 1);

    let unknown = call(
        &public,
        Method::GET,
        "/portal-images/0123456789abcdef0123456789abcdef",
        Vec::new(),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);

    env.forget().await;
}

#[tokio::test]
async fn a_body_over_two_megabytes_a_text_file_and_an_empty_body_are_refused() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let too_big = env.upload(png(MAX_IMAGE_BYTES + 1)).await;
    let far_too_big = env.upload(png(2 * MAX_IMAGE_BYTES + 1)).await;
    let text = env.upload(b"just some text".to_vec()).await;
    let empty = env.upload(Vec::new()).await;
    let largest = env.upload(png(MAX_IMAGE_BYTES)).await;

    assert_eq!(too_big.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(far_too_big.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(text.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(empty.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(largest.status, StatusCode::CREATED);
    assert_eq!(env.listed(env.deployment).await.len(), 1);
    assert_eq!(env.images.keys().len(), 1);

    env.forget().await;
}

#[tokio::test]
async fn the_list_is_newest_first_and_holds_none_of_another_deployment() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let mut ids = Vec::new();
    for length in [20, 30, 40] {
        let created = env.upload(png(length)).await;
        assert_eq!(created.status, StatusCode::CREATED);
        ids.push(created.json()["id"].clone());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let other = env.upload_to(env.other_deployment, png(50)).await.json();

    let listed = env.listed(env.deployment).await;
    let elsewhere = env.listed(env.other_deployment).await;

    ids.reverse();
    assert_eq!(
        listed
            .iter()
            .map(|image| image["id"].clone())
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(listed[0]["size_bytes"], 40);
    assert_eq!(elsewhere.len(), 1);
    assert_eq!(elsewhere[0]["id"], other["id"]);

    env.forget().await;
}

#[tokio::test]
async fn a_deleted_image_leaves_the_list_and_its_url_answers_not_found() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let kept = env.upload(png(20)).await.json();
    let removed = env.upload(png(30)).await.json();
    let id = removed["id"].as_str().unwrap();
    let removed_url = path_of(removed["url"].as_str().unwrap()).to_string();
    let public = Router::new()
        .typed_get(portal_image_handler)
        .with_state(env.app_state());
    assert_eq!(
        call(&public, Method::GET, &removed_url, Vec::new())
            .await
            .status,
        StatusCode::OK
    );

    let deleted = call(
        &env.owner_app(),
        Method::DELETE,
        &format!("{}/{id}", env.collection(env.deployment)),
        Vec::new(),
    )
    .await;
    let again = call(
        &env.owner_app(),
        Method::DELETE,
        &format!("{}/{id}", env.collection(env.deployment)),
        Vec::new(),
    )
    .await;
    let from_another_deployment = call(
        &env.owner_app(),
        Method::DELETE,
        &format!(
            "{}/{}",
            env.collection(env.other_deployment),
            kept["id"].as_str().unwrap()
        ),
        Vec::new(),
    )
    .await;

    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_empty());
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert_eq!(from_another_deployment.status, StatusCode::NOT_FOUND);
    let listed = env.listed(env.deployment).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], kept["id"]);
    assert_eq!(
        call(&public, Method::GET, &removed_url, Vec::new())
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(env.images.keys().len(), 1);

    env.forget().await;
}

#[tokio::test]
async fn the_fifty_first_upload_is_refused_and_stores_nothing() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    for _ in 0..50 {
        let created = env.upload(png(16)).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.json());
    }

    let refused = env.upload(png(16)).await;

    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert!(
        refused.json().to_string().contains("50"),
        "{}",
        refused.json()
    );
    assert_eq!(env.listed(env.deployment).await.len(), 50);
    assert_eq!(env.images.keys().len(), 50);
    assert_eq!(
        env.upload_to(env.other_deployment, png(16)).await.status,
        StatusCode::CREATED
    );

    env.forget().await;
}

#[tokio::test]
async fn a_caller_without_the_right_is_refused_like_on_the_other_branding_endpoints() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let created = env.upload(png(16)).await.json();
    let one = format!(
        "{}/{}",
        env.collection(env.deployment),
        created["id"].as_str().unwrap()
    );
    let collection = env.collection(env.deployment);
    let viewer = env.app(user(env.viewer));
    let stranger = env.app(user(env.stranger));

    let viewer_list = call(&viewer, Method::GET, &collection, Vec::new()).await;
    let viewer_upload = call(&viewer, Method::POST, &collection, png(16)).await;
    let viewer_delete = call(&viewer, Method::DELETE, &one, Vec::new()).await;
    let stranger_list = call(&stranger, Method::GET, &collection, Vec::new()).await;
    let stranger_upload = call(&stranger, Method::POST, &collection, png(16)).await;
    let stranger_delete = call(&stranger, Method::DELETE, &one, Vec::new()).await;

    assert_eq!(viewer_list.status, StatusCode::OK);
    for refused in [
        &viewer_upload,
        &viewer_delete,
        &stranger_list,
        &stranger_upload,
        &stranger_delete,
    ] {
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
    }
    assert_eq!(viewer_upload.json(), stranger_upload.json());
    assert_eq!(env.listed(env.deployment).await.len(), 1);
    assert_eq!(env.images.keys().len(), 1);

    env.forget().await;
}

#[tokio::test]
async fn the_images_of_a_deployment_cannot_be_listed_through_another_organisation() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let rival = Env::new(env.pool.clone()).await;

    let reply = call(
        &rival.owner_app(),
        Method::GET,
        &format!(
            "/organisations/{}/deployments/{}/portal-images",
            rival.organisation, env.deployment
        ),
        Vec::new(),
    )
    .await;

    assert_eq!(reply.status, StatusCode::NOT_FOUND);

    rival.forget().await;
    env.forget().await;
}

const SVG: &str = "<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"><rect width=\"4\" height=\"4\"/></svg>";

#[tokio::test]
async fn spec_pi_10_an_uploaded_svg_is_read_back_with_its_type_nosniff_and_the_csp() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let created = env.upload(SVG.as_bytes().to_vec()).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.json());
    let created = created.json();
    assert_eq!(created["content_type"], "image/svg+xml");
    assert_eq!(created["size_bytes"], SVG.len());
    let url = created["url"].as_str().expect("a url").to_string();

    let public = Router::new()
        .typed_get(portal_image_handler)
        .with_state(env.app_state());
    let read = call(&public, Method::GET, path_of(&url), Vec::new()).await;
    let listed = env.listed(env.deployment).await;

    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.body, SVG.as_bytes());
    assert_eq!(read.header("content-type"), "image/svg+xml");
    assert_eq!(read.header("x-content-type-options"), "nosniff");
    assert_eq!(read.header("content-security-policy"), CSP);
    assert_eq!(
        read.header("cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["content_type"], "image/svg+xml");

    env.forget().await;
}

#[tokio::test]
async fn spec_pi_11_an_svg_with_active_content_or_another_root_is_refused_and_stores_nothing() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let mut answers = Vec::new();
    for (body, active) in [
        ("<svg><script>alert(1)</script></svg>", true),
        ("<svg xmlns:svg=\"x\"><svg:SCRIPT/></svg>", true),
        ("<svg onload=\"alert(1)\"></svg>", true),
        ("<svg><rect ONCLICK=\"x\"/></svg>", true),
        ("<svg><a xlink:href=\" JaVaScRiPt:alert(1)\"/></svg>", true),
        ("<svg><foreignObject><div/></foreignObject></svg>", true),
        ("<?xml version=\"1.0\"?><html><svg/></html>", false),
        ("<svg><rect", false),
    ] {
        answers.push((body, active, env.upload(body.as_bytes().to_vec()).await));
    }

    for (body, active, reply) in &answers {
        assert_eq!(reply.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{body}");
        assert_eq!(
            reply.json().to_string().contains("active content"),
            *active,
            "{body}: {}",
            reply.json()
        );
    }
    assert!(env.listed(env.deployment).await.is_empty());
    assert!(env.images.keys().is_empty());

    env.forget().await;
}

#[tokio::test]
async fn spec_pi_12_a_png_read_carries_the_content_security_policy_too() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let created = env.upload(png(64)).await.json();
    let public = Router::new()
        .typed_get(portal_image_handler)
        .with_state(env.app_state());

    let read = call(
        &public,
        Method::GET,
        path_of(created["url"].as_str().unwrap()),
        Vec::new(),
    )
    .await;

    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.header("content-type"), "image/png");
    assert_eq!(read.header("content-security-policy"), CSP);
    assert_eq!(read.header("x-content-type-options"), "nosniff");

    env.forget().await;
}
