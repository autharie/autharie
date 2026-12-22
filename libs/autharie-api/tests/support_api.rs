mod support;

use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::support::{
        support_routes,
        tickets::{
            create_ticket_handler, get_ticket_handler, list_tickets_handler, reopen_ticket_handler,
            reply_ticket_handler, resolve_ticket_handler,
        },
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
use sqlx::{Connection, PgConnection, PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

use support::as_stored;

const SERIAL_LOCK: i64 = 7_207_120_703;
const VIEW_MEMBERS: i64 = 1 << 6;

async fn serial() -> PgConnection {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL was checked by pool()");
    let mut connection = PgConnection::connect(&url).await.expect("a connection");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(SERIAL_LOCK)
        .execute(&mut connection)
        .await
        .expect("the lock");

    connection
}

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

fn state(pool: &PgPool) -> AppState {
    AppState {
        args: Arc::new(Args::default()),
        service: AutharieService::new(pool.clone()),
        certificate_source: None,
        quickwit_search: None,
        quickwit_traces: None,
        billing: None,
        support: None,
        dataplane_releases: None,
        dump_store: None,
    }
}

struct Member {
    user: Uuid,
    organisation: Uuid,
}

impl Member {
    async fn seed(pool: &PgPool) -> Self {
        let user = Uuid::new_v4();
        let organisation = Uuid::new_v4();
        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'Ada', $3)")
            .bind(user)
            .bind(format!("{user}@support-api.test"))
            .bind(user.to_string())
            .execute(pool)
            .await
            .expect("a user");
        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, 'support api', $2, $3, 'active', 'free', 5, 5, 5, now(), now())",
        )
        .bind(organisation)
        .bind(organisation.to_string())
        .bind(user)
        .execute(pool)
        .await
        .expect("an organisation");

        let member = Uuid::new_v4();
        let role = Uuid::new_v4();
        sqlx::query("INSERT INTO members (id, user_id, organisation_id) VALUES ($1, $2, $3)")
            .bind(member)
            .bind(user)
            .bind(organisation)
            .execute(pool)
            .await
            .expect("a member");
        sqlx::query(
            "INSERT INTO roles (id, name, permissions, organisation_id) VALUES ($1, $2, $3, $4)",
        )
        .bind(role)
        .bind(format!("role-{role}"))
        .bind(VIEW_MEMBERS)
        .bind(organisation)
        .execute(pool)
        .await
        .expect("a role");
        sqlx::query("INSERT INTO member_roles (member_id, role_id) VALUES ($1, $2)")
            .bind(member)
            .bind(role)
            .execute(pool)
            .await
            .expect("a grant");

        Self { user, organisation }
    }

    fn identity(&self) -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: self.user.to_string(),
            username: "support".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn client(&self, pool: &PgPool) -> Client {
        Client(
            Router::new()
                .typed_post(create_ticket_handler)
                .typed_get(list_tickets_handler)
                .typed_get(get_ticket_handler)
                .typed_post(reply_ticket_handler)
                .typed_post(resolve_ticket_handler)
                .typed_post(reopen_ticket_handler)
                .layer(Extension(self.identity()))
                .with_state(state(pool)),
        )
    }

    fn tickets(&self) -> String {
        format!("/organisations/{}/support/tickets", self.organisation)
    }

    async fn deployment(&self, pool: &PgPool, deleted: bool) -> Uuid {
        let plane = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO data_planes \
             (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
              capacity_storage_gib, created_at, updated_at) \
             VALUES ($1, 'shared', $2, 'active', 8000, 16384, 200, now(), now())",
        )
        .bind(plane)
        .bind(format!("sa-{plane}"))
        .execute(pool)
        .await
        .expect("a data plane");

        let id = Uuid::new_v4();
        let name = format!("s{}", &id.simple().to_string()[..12]);
        sqlx::query(
            "INSERT INTO deployments \
             (id, organisation_id, dataplane_id, name, kind, status, namespace, environment, \
              version, cpu_millis, memory_mib, storage_gib, created_by, created_at, updated_at, \
              deleted_at, auto_upgrade, hostname_slug, distribution) \
             VALUES ($1, $2, $3, $4, 'ferriskey', 'successful', $5, 'development', '26.0.1', \
                     500, 1024, 1, $6, now(), now(), CASE WHEN $7 THEN now() END, 'manual', $4, \
                     'shared')",
        )
        .bind(id)
        .bind(self.organisation)
        .bind(plane)
        .bind(&name)
        .bind(format!("support-{name}"))
        .bind(self.user)
        .bind(deleted)
        .execute(pool)
        .await
        .expect("a deployment");

        id
    }
}

struct Client(Router);

impl Client {
    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(match body {
                Some(body) => Body::from(body.to_string()),
                None => Body::empty(),
            })
            .expect("a request");

        let response = self.0.clone().oneshot(request).await.expect("a response");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");

        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

fn organisation_ticket() -> Value {
    json!({
        "scope": "organisation",
        "category": "outage",
        "severity": "blocked",
        "subject": "It is down",
        "description": "Since noon",
        "application": "billing-ui",
        "context": {"health": {"ok": false}},
        "hints": ["restart"]
    })
}

async fn open(client: &Client, member: &Member) -> Value {
    let (status, created) = client
        .call(Method::POST, &member.tickets(), Some(organisation_ticket()))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    created["data"].clone()
}

async fn forget(pool: &PgPool, members: &[&Member]) {
    for member in members {
        for sql in [
            "DELETE FROM support_outbox WHERE ticket_id IN \
             (SELECT id FROM support_tickets WHERE organisation_id = $1)",
            "DELETE FROM support_messages WHERE ticket_id IN \
             (SELECT id FROM support_tickets WHERE organisation_id = $1)",
            "DELETE FROM support_tickets WHERE organisation_id = $1",
            "DELETE FROM deployments WHERE organisation_id = $1",
            "DELETE FROM member_roles WHERE member_id IN \
             (SELECT id FROM members WHERE organisation_id = $1)",
            "DELETE FROM members WHERE organisation_id = $1",
            "DELETE FROM roles WHERE organisation_id = $1",
            "DELETE FROM organisations WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(member.organisation)
                .execute(pool)
                .await
                .expect("cleanup");
        }
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(member.user)
            .execute(pool)
            .await
            .expect("cleanup");
    }
}

#[tokio::test]
async fn a_ticket_is_created_read_and_listed() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let ada = Member::seed(&pool).await;
    let client = ada.client(&pool);

    let created = open(&client, &ada).await;
    let id = created["ticket"]["id"].as_str().unwrap();

    assert_eq!(created["ticket"]["status"], "open");
    assert_eq!(created["ticket"]["scope"], "organisation");
    assert_eq!(created["ticket"]["severity"], "blocked");
    assert_eq!(created["ticket"]["requester_name"], "Ada");
    assert_eq!(created["ticket"]["application"], "billing-ui");
    assert_eq!(created["ticket"]["context"]["health"]["ok"], false);
    assert_eq!(created["ticket"]["hints"], json!(["restart"]));
    assert!(
        created["ticket"]["reference"]
            .as_str()
            .unwrap()
            .starts_with("AUT-")
    );
    assert!(created["ticket"].get("outbox").is_none());
    assert_eq!(created["messages"].as_array().unwrap().len(), 1);
    assert_eq!(created["messages"][0]["author_kind"], "customer");
    assert_eq!(created["messages"][0]["body"], "Since noon");

    let (status, read) = client
        .call(Method::GET, &format!("{}/{id}", ada.tickets()), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["data"], as_stored(&created));

    let (status, listed) = client.call(Method::GET, &ada.tickets(), None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
    assert_eq!(listed["data"][0]["id"], id);
    assert_eq!(listed["next_cursor"], Value::Null);

    let (status, paged) = client
        .call(Method::GET, &format!("{}?limit=1", ada.tickets()), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{paged}");
    assert_eq!(paged["data"].as_array().unwrap().len(), 1);

    forget(&pool, &[&ada]).await;
}

#[tokio::test]
async fn a_reply_is_appended_and_a_ticket_resolves_then_reopens() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let ada = Member::seed(&pool).await;
    let client = ada.client(&pool);
    let id = open(&client, &ada).await["ticket"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ticket = format!("{}/{id}", ada.tickets());

    let (status, reply) = client
        .call(
            Method::POST,
            &format!("{ticket}/messages"),
            Some(json!({"body": "Any news?"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{reply}");
    assert_eq!(reply["data"]["body"], "Any news?");
    assert_eq!(reply["data"]["author_kind"], "customer");

    let (_, read) = client.call(Method::GET, &ticket, None).await;
    assert_eq!(read["data"]["messages"].as_array().unwrap().len(), 2);

    let (status, resolved) = client
        .call(Method::POST, &format!("{ticket}/resolve"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{resolved}");
    assert_eq!(resolved["data"]["status"], "done");

    let (status, again) = client
        .call(Method::POST, &format!("{ticket}/resolve"), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");

    let (status, closed) = client
        .call(
            Method::POST,
            &format!("{ticket}/messages"),
            Some(json!({"body": "Too late"})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{closed}");

    let (status, reopened) = client
        .call(Method::POST, &format!("{ticket}/reopen"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    assert_eq!(reopened["data"]["status"], "open");

    let (status, not_done) = client
        .call(Method::POST, &format!("{ticket}/reopen"), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{not_done}");

    forget(&pool, &[&ada]).await;
}

#[tokio::test]
async fn a_member_of_another_organisation_cannot_reach_the_ticket() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let ada = Member::seed(&pool).await;
    let eve = Member::seed(&pool).await;
    let id = open(&ada.client(&pool), &ada).await["ticket"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let theirs = eve.client(&pool);

    let own = format!("{}/{id}", eve.tickets());
    for (method, uri, body) in [
        (Method::GET, own.clone(), None),
        (
            Method::POST,
            format!("{own}/messages"),
            Some(json!({"body": "hi"})),
        ),
        (Method::POST, format!("{own}/resolve"), None),
        (Method::POST, format!("{own}/reopen"), None),
    ] {
        let (status, refused) = theirs.call(method, &uri, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
    }

    let (status, listed) = theirs.call(Method::GET, &eve.tickets(), None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(listed["data"].as_array().unwrap().is_empty());

    let (status, refused) = theirs
        .call(Method::GET, &format!("{}/{id}", ada.tickets()), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");

    forget(&pool, &[&ada, &eve]).await;
}

#[tokio::test]
async fn without_a_token_the_routes_answer_401() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let ada = Member::seed(&pool).await;
    let state = state(&pool);
    let client = Client(support_routes(state.clone()).with_state(state));

    let (status, _) = client.call(Method::GET, &ada.tickets(), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = client
        .call(Method::POST, &ada.tickets(), Some(organisation_ticket()))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    forget(&pool, &[&ada]).await;
}

#[tokio::test]
async fn a_malformed_body_is_refused_and_nothing_is_stored() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let ada = Member::seed(&pool).await;
    let client = ada.client(&pool);

    let oversize = "x".repeat(200_001);
    let mut cases = Vec::new();
    for (field, value) in [
        ("subject", json!("   ")),
        ("severity", json!("catastrophic")),
        ("scope", json!("planet")),
        ("context", json!({"blob": oversize})),
        ("context", json!([1])),
        ("hints", json!({"not": "an array"})),
        ("deployment_id", json!(Uuid::new_v4())),
    ] {
        let mut body = organisation_ticket();
        body[field] = value;
        cases.push((field, body));
    }

    for (field, body) in cases {
        let (status, refused) = client.call(Method::POST, &ada.tickets(), Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {refused}");
    }

    let (status, _) = client
        .call(Method::POST, &ada.tickets(), Some(json!({"subject": "x"})))
        .await;
    assert!(status.is_client_error());

    let (_, listed) = client.call(Method::GET, &ada.tickets(), None).await;
    assert!(listed["data"].as_array().unwrap().is_empty());

    let id = open(&client, &ada).await["ticket"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, refused) = client
        .call(
            Method::POST,
            &format!("{}/{id}/messages", ada.tickets()),
            Some(json!({"body": "  "})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

    forget(&pool, &[&ada]).await;
}

#[tokio::test]
async fn a_deployment_ticket_needs_a_live_deployment_of_the_organisation() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let ada = Member::seed(&pool).await;
    let eve = Member::seed(&pool).await;
    let client = ada.client(&pool);
    let own = ada.deployment(&pool, false).await;
    let gone = ada.deployment(&pool, true).await;
    let foreign = eve.deployment(&pool, false).await;

    for deployment in [foreign, gone, Uuid::new_v4()] {
        let mut body = organisation_ticket();
        body["scope"] = json!("deployment");
        body["deployment_id"] = json!(deployment);
        let (status, refused) = client.call(Method::POST, &ada.tickets(), Some(body)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
    }

    let mut body = organisation_ticket();
    body["scope"] = json!("deployment");
    body["deployment_id"] = json!(own);
    let (status, created) = client.call(Method::POST, &ada.tickets(), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["data"]["ticket"]["scope"], "deployment");
    assert_eq!(
        created["data"]["ticket"]["deployment_id"],
        json!(own.to_string())
    );

    let (_, listed) = client.call(Method::GET, &ada.tickets(), None).await;
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);

    forget(&pool, &[&ada, &eve]).await;
}
