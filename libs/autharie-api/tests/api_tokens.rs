use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    auth_middleware,
    handlers::{
        members::list_members::list_members_handler,
        organisations::api_tokens::{
            create_api_token_handler, list_api_tokens_handler, revoke_api_token_handler,
        },
        users::get_user_organisations::get_user_organisations_handler,
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::AutharieService;
use axum::{
    Extension, Router,
    body::Body,
    http::{Method, Request, StatusCode},
    middleware::from_fn_with_state,
};
use axum_extra::routing::RouterExt;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

const VIEW_INSTANCES: i64 = 1 << 2;
const VIEW_MEMBERS: i64 = 1 << 6;
const MANAGE_MEMBERS: i64 = 1 << 8;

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
    other_organisation: Uuid,
    owner: Uuid,
    manager: Uuid,
    stranger: Uuid,
    members_role: Uuid,
    instances_role: Uuid,
    manager_role: Uuid,
}

impl Env {
    async fn new(pool: PgPool) -> Self {
        let env = Self {
            pool,
            organisation: Uuid::new_v4(),
            other_organisation: Uuid::new_v4(),
            owner: Uuid::new_v4(),
            manager: Uuid::new_v4(),
            stranger: Uuid::new_v4(),
            members_role: Uuid::new_v4(),
            instances_role: Uuid::new_v4(),
            manager_role: Uuid::new_v4(),
        };

        for (user, name) in [
            (env.owner, "Owner"),
            (env.manager, "Manager"),
            (env.stranger, "Stranger"),
        ] {
            sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, $3, $4)")
                .bind(user)
                .bind(format!("{user}@api-tokens-api.test"))
                .bind(name)
                .bind(user.to_string())
                .execute(&env.pool)
                .await
                .expect("a user");
        }
        for organisation in [env.organisation, env.other_organisation] {
            sqlx::query(
                "INSERT INTO organisations \
                 (id, name, slug, owner_id, status, plan, max_instances, max_users, \
                  max_storage_gb, created_at, updated_at) \
                 VALUES ($1, $2, $2, $3, 'active', 'starter', 5, 5, 5, now(), now())",
            )
            .bind(organisation)
            .bind(format!("at-{organisation}"))
            .bind(env.owner)
            .execute(&env.pool)
            .await
            .expect("an organisation");
        }
        for (role, name, permissions) in [
            (env.members_role, "members", VIEW_MEMBERS),
            (env.instances_role, "instances", VIEW_INSTANCES),
            (
                env.manager_role,
                "manager",
                VIEW_MEMBERS | MANAGE_MEMBERS | VIEW_INSTANCES,
            ),
        ] {
            sqlx::query(
                "INSERT INTO roles (id, name, permissions, organisation_id) VALUES ($1, $2, $3, $4)",
            )
            .bind(role)
            .bind(name)
            .bind(permissions)
            .bind(env.organisation)
            .execute(&env.pool)
            .await
            .expect("a role");
        }
        env.join(env.manager, &[env.manager_role]).await;
        env
    }

    async fn join(&self, user: Uuid, roles: &[Uuid]) {
        let member = Uuid::new_v4();
        sqlx::query("INSERT INTO members (id, user_id, organisation_id) VALUES ($1, $2, $3)")
            .bind(member)
            .bind(user)
            .bind(self.organisation)
            .execute(&self.pool)
            .await
            .expect("a member");
        self.hold(member, roles).await;
    }

    async fn hold(&self, member: Uuid, roles: &[Uuid]) {
        for role in roles {
            sqlx::query("INSERT INTO member_roles (member_id, role_id) VALUES ($1, $2)")
                .bind(member)
                .bind(role)
                .execute(&self.pool)
                .await
                .expect("a grant");
        }
    }

    async fn member_of(&self, user: Uuid) -> Uuid {
        sqlx::query_scalar("SELECT id FROM members WHERE user_id = $1 AND organisation_id = $2")
            .bind(user)
            .bind(self.organisation)
            .fetch_one(&self.pool)
            .await
            .expect("a member row")
    }

    async fn forget(&self) {
        for (statement, id) in [
            (
                "DELETE FROM member_roles WHERE member_id IN (SELECT id FROM members WHERE organisation_id = $1)",
                self.organisation,
            ),
            (
                "DELETE FROM members WHERE organisation_id = $1",
                self.organisation,
            ),
            ("DELETE FROM organisations WHERE id = $1", self.organisation),
            (
                "DELETE FROM organisations WHERE id = $1",
                self.other_organisation,
            ),
            ("DELETE FROM users WHERE id = $1", self.owner),
            ("DELETE FROM users WHERE id = $1", self.manager),
            ("DELETE FROM users WHERE id = $1", self.stranger),
        ] {
            sqlx::query(statement)
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
    }

    fn state(&self) -> AppState {
        AppState {
            args: Arc::new(Args::default()),
            service: AutharieService::new(self.pool.clone()),
            certificate_source: None,
            quickwit_search: None,
            quickwit_traces: None,
            billing: None,
            support: None,
            dataplane_releases: None,
            dump_store: None,
        }
    }

    fn user_app(&self, sub: Uuid) -> Router {
        Router::new()
            .typed_get(list_api_tokens_handler)
            .typed_post(create_api_token_handler)
            .typed_delete(revoke_api_token_handler)
            .layer(Extension(user(sub)))
            .with_state(self.state())
    }

    fn gated_app(&self) -> Router {
        Router::new()
            .typed_get(list_api_tokens_handler)
            .typed_post(create_api_token_handler)
            .typed_delete(revoke_api_token_handler)
            .typed_get(list_members_handler)
            .typed_get(get_user_organisations_handler)
            .layer(from_fn_with_state(
                AutharieService::new(self.pool.clone()),
                auth_middleware::<AutharieService>,
            ))
            .with_state(self.state())
    }

    fn tokens(&self) -> String {
        format!("/organisations/{}/api-tokens", self.organisation)
    }

    fn members(&self) -> String {
        format!("/organisations/{}/members", self.organisation)
    }

    async fn create(&self, by: Uuid, name: &str, role: Uuid, days: Value) -> (StatusCode, Value) {
        call(
            &self.user_app(by),
            Method::POST,
            &self.tokens(),
            None,
            Some(json!({ "name": name, "role_id": role, "expires_in_days": days }).to_string()),
        )
        .await
    }

    async fn secret_of(&self, by: Uuid, name: &str, role: Uuid) -> (String, Uuid) {
        let (status, created) = self.create(by, name, role, json!(30)).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let secret = created["data"]["secret"].as_str().expect("a secret");
        let id = created["data"]["id"].as_str().expect("an id");
        (secret.to_string(), id.parse().expect("a uuid"))
    }

    async fn as_token(&self, secret: &str, method: Method, uri: &str) -> StatusCode {
        call(&self.gated_app(), method, uri, Some(secret), None)
            .await
            .0
    }
}

fn user(sub: Uuid) -> Identity {
    Identity::User(User {
        id: sub.to_string(),
        username: "at".to_string(),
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
    bearer: Option<&str>,
    body: Option<String>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(bearer) = bearer {
        request = request.header("authorization", format!("Bearer {bearer}"));
    }
    let request = request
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

#[tokio::test]
async fn a_created_token_calls_a_route_of_its_organisation_and_a_revoked_one_gets_401() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let (status, created) = env
        .create(env.owner, "ci", env.members_role, json!(90))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let data = &created["data"];
    let secret = data["secret"].as_str().expect("a secret").to_string();
    assert!(secret.starts_with("aut_"));
    assert_eq!(secret.len(), 47);
    assert_eq!(data["name"], "ci");
    assert_eq!(data["role_id"], env.members_role.to_string());
    assert_eq!(data["role_name"], "members");
    assert_eq!(data["created_by"]["id"], env.owner.to_string());
    assert_eq!(data["created_by"]["name"], "Owner");
    assert!(data["expires_at"].is_string());
    assert!(data["last_used_at"].is_null());
    let id: Uuid = data["id"].as_str().unwrap().parse().unwrap();

    let stored: Vec<u8> = sqlx::query_scalar("SELECT secret_hash FROM api_tokens WHERE id = $1")
        .bind(id)
        .fetch_one(&env.pool)
        .await
        .expect("a stored hash");
    assert_eq!(stored.len(), 32);
    let row_text: String =
        sqlx::query_scalar("SELECT api_tokens::text FROM api_tokens WHERE id = $1")
            .bind(id)
            .fetch_one(&env.pool)
            .await
            .expect("a row");
    assert!(!row_text.contains(secret.trim_start_matches("aut_")));

    let (status, listed) = call(
        &env.user_app(env.owner),
        Method::GET,
        &env.tokens(),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    let rows = listed["data"].as_array().expect("a list");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].get("secret").is_none());
    assert!(!listed.to_string().contains(&secret));
    assert!(rows[0]["last_used_at"].is_null());

    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::OK
    );

    let (_, listed) = call(
        &env.user_app(env.owner),
        Method::GET,
        &env.tokens(),
        None,
        None,
    )
    .await;
    assert!(listed["data"][0]["last_used_at"].is_string());

    let (status, _) = call(
        &env.user_app(env.owner),
        Method::DELETE,
        &format!("{}/{id}", env.tokens()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::UNAUTHORIZED
    );
    let (status, _) = call(
        &env.user_app(env.owner),
        Method::DELETE,
        &format!("{}/{id}", env.tokens()),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    env.forget().await;
}

#[tokio::test]
async fn unknown_malformed_and_expired_tokens_are_401() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let (secret, id) = env.secret_of(env.owner, "ci", env.members_role).await;
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::OK
    );

    sqlx::query("UPDATE api_tokens SET expires_at = now() - interval '1 second' WHERE id = $1")
        .bind(id)
        .execute(&env.pool)
        .await
        .expect("expired");
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::UNAUTHORIZED
    );

    let unknown = "aut_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    for bearer in [
        unknown,
        "aut_",
        "aut_short",
        "aut_%%%",
        &format!("{secret}x"),
    ] {
        let (status, body) = call(
            &env.gated_app(),
            Method::GET,
            &env.members(),
            Some(bearer),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{bearer}");
        assert_eq!(body["code"], "E_AUTHENTICATION_FAILED");
        assert!(!body.to_string().contains(bearer));
    }

    env.forget().await;
}

#[tokio::test]
async fn a_token_is_refused_outside_its_organisation_and_on_the_token_routes() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let (secret, id) = env.secret_of(env.owner, "ci", env.members_role).await;

    for (method, uri) in [
        (
            Method::GET,
            format!("/organisations/{}/members", env.other_organisation),
        ),
        (Method::GET, "/users/@me/organisations".to_string()),
        (Method::GET, env.tokens()),
        (Method::POST, env.tokens()),
        (Method::DELETE, format!("{}/{id}", env.tokens())),
        (Method::GET, format!("{}/", env.tokens())),
        (
            Method::GET,
            format!("/organisations/{}x/members", env.organisation),
        ),
        (
            Method::GET,
            format!(
                "/organisations/{}/../{}/members",
                env.organisation, env.other_organisation
            ),
        ),
    ] {
        assert_eq!(
            env.as_token(&secret, method.clone(), &uri).await,
            StatusCode::FORBIDDEN,
            "{method} {uri}"
        );
    }

    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM api_tokens WHERE id = $1 AND revoked_at IS NULL")
            .bind(id)
            .fetch_one(&env.pool)
            .await
            .expect("a count");
    assert_eq!(remaining, 1);

    env.forget().await;
}

#[tokio::test]
async fn a_token_holds_its_role_and_nothing_more() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let (secret, _) = env
        .secret_of(env.owner, "instances-only", env.instances_role)
        .await;

    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::FORBIDDEN
    );

    env.forget().await;
}

#[tokio::test]
async fn lowering_or_removing_the_creator_lowers_or_removes_the_token_on_the_next_request() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;
    let (secret, _) = env.secret_of(env.manager, "ci", env.members_role).await;
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::OK
    );

    let member = env.member_of(env.manager).await;
    sqlx::query("DELETE FROM member_roles WHERE member_id = $1 AND role_id = $2")
        .bind(member)
        .bind(env.manager_role)
        .execute(&env.pool)
        .await
        .expect("demoted");
    env.hold(member, &[env.instances_role]).await;
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::FORBIDDEN
    );

    env.hold(member, &[env.manager_role]).await;
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::OK
    );

    sqlx::query("UPDATE roles SET permissions = $2 WHERE id = $1")
        .bind(env.members_role)
        .bind(VIEW_INSTANCES)
        .execute(&env.pool)
        .await
        .expect("role changed");
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::FORBIDDEN
    );
    sqlx::query("UPDATE roles SET permissions = $2 WHERE id = $1")
        .bind(env.members_role)
        .bind(VIEW_MEMBERS)
        .execute(&env.pool)
        .await
        .expect("role restored");
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::OK
    );

    sqlx::query("DELETE FROM member_roles WHERE member_id = $1")
        .bind(member)
        .execute(&env.pool)
        .await
        .expect("emptied");
    sqlx::query("DELETE FROM members WHERE id = $1")
        .bind(member)
        .execute(&env.pool)
        .await
        .expect("removed");
    assert_eq!(
        env.as_token(&secret, Method::GET, &env.members()).await,
        StatusCode::FORBIDDEN
    );

    env.forget().await;
}

#[tokio::test]
async fn creating_is_refused_without_the_right_the_role_or_a_valid_request() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    let (status, body) = env
        .create(env.stranger, "ci", env.members_role, json!(30))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    env.join(env.stranger, &[env.members_role]).await;
    let (status, _) = env
        .create(env.stranger, "ci", env.members_role, json!(30))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(
        &env.user_app(env.stranger),
        Method::GET,
        &env.tokens(),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = env
        .create(env.manager, "wide", env.manager_role, json!(30))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    sqlx::query("UPDATE roles SET permissions = $2 WHERE id = $1")
        .bind(env.instances_role)
        .bind(VIEW_INSTANCES | (1 << 5))
        .execute(&env.pool)
        .await
        .expect("a wider role");
    let (status, _) = env
        .create(env.manager, "too-wide", env.instances_role, json!(30))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _) = env
        .create(env.owner, "ghost", Uuid::new_v4(), json!(30))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let foreign_role = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO roles (id, name, permissions, organisation_id) VALUES ($1, 'foreign', 0, $2)",
    )
    .bind(foreign_role)
    .bind(env.other_organisation)
    .execute(&env.pool)
    .await
    .expect("a foreign role");
    let (status, _) = env
        .create(env.owner, "foreign", foreign_role, json!(30))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    for (name, days) in [("", json!(30)), ("a\nb", json!(30)), ("ok", json!(7))] {
        let (status, _) = env.create(env.owner, name, env.members_role, days).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name:?}");
    }
    let (status, _) = call(
        &env.user_app(env.owner),
        Method::POST,
        &env.tokens(),
        None,
        Some(json!({ "name": "ok", "role_id": env.members_role }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = env
        .create(env.owner, "dup", env.members_role, json!(null))
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = env
        .create(env.owner, "dup", env.members_role, json!(30))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    env.forget().await;
}

#[tokio::test]
async fn the_twenty_sixth_token_is_a_conflict() {
    let Some(pool) = pool().await else {
        return;
    };
    let env = Env::new(pool).await;

    for index in 0..25 {
        let (status, body) = env
            .create(env.owner, &format!("t{index}"), env.members_role, json!(30))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, _) = env
        .create(env.owner, "t25", env.members_role, json!(30))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    env.forget().await;
}
