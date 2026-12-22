//! What a request does outside the database must not hold a connection to it.
//!
//! The service gets a pool of one connection, and each test asks for that
//! connection while the outside work is under way.

use std::{collections::HashSet, time::Duration};

use autharie_auth::{Client, Identity, User};
use autharie_core::{
    AutharieService, CoreError, RealmAdmin,
    action::{ActionId, ActionScope, commands::AckActionsCommand},
    dataplane::value_objects::DataPlaneId,
    logs::{
        LogFacets, LogLevel, LogSearchFilter, LogSearchResult, LogSearchWindow, LogSignatureCount,
        commands::SearchLogsCommand, ports::LogSearchIndex,
    },
    organisation::{OrganisationId, invitation::InvitedEmail, ports::InvitationService},
    traces::{
        TraceDetail, TraceFacets, TraceSearchFilter, TraceSearchResult,
        commands::{ReadTraceCommand, SearchTracesCommand},
        ports::TraceSearchIndex,
    },
};
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use chrono::Utc;
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use uuid::Uuid;

async fn pool() -> Option<PgPool> {
    let Some(url) = std::env::var("DATABASE_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(
            std::env::var("REQUIRE_DATABASE_URL").is_err(),
            "REQUIRE_DATABASE_URL is set but DATABASE_URL is not"
        );
        eprintln!("skipped: DATABASE_URL is not set");
        return None;
    };

    Some(
        PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(2))
            .connect(&url)
            .await
            .expect("DATABASE_URL is set but the database is unreachable"),
    )
}

struct Estate {
    organisation: Uuid,
    owner: Uuid,
}

impl Estate {
    async fn new(pool: &PgPool) -> Self {
        let estate = Self {
            organisation: Uuid::new_v4(),
            owner: Uuid::new_v4(),
        };
        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'owner', $3)")
            .bind(estate.owner)
            .bind(format!("{}@connections.test", estate.owner))
            .bind(estate.owner.to_string())
            .execute(pool)
            .await
            .expect("a user");
        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, $2, $2, $3, 'active', 'starter', 5, 5, 5, now(), now())",
        )
        .bind(estate.organisation)
        .bind(format!("connections-{}", estate.organisation))
        .bind(estate.owner)
        .execute(pool)
        .await
        .expect("an organisation");
        estate
    }

    fn caller(&self) -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: self.owner.to_string(),
            username: "owner".to_string(),
            email: None,
            name: None,
            roles: Vec::new(),
        })
    }

    fn id(&self) -> OrganisationId {
        OrganisationId(self.organisation)
    }

    async fn forget(self, pool: &PgPool) {
        for (statement, id) in [
            ("DELETE FROM organisations WHERE id = $1", self.organisation),
            ("DELETE FROM users WHERE id = $1", self.owner),
        ] {
            sqlx::query(statement)
                .bind(id)
                .execute(pool)
                .await
                .expect("cleanup");
        }
    }
}

struct Index(PgPool);

impl Index {
    async fn needs_a_connection(&self) -> Result<(), CoreError> {
        self.0
            .acquire()
            .await
            .map(drop)
            .map_err(|_| CoreError::InternalError("the request kept the connection".to_string()))
    }
}

impl LogSearchIndex for Index {
    async fn search(
        &self,
        _: OrganisationId,
        _: LogSearchFilter,
    ) -> Result<LogSearchResult, CoreError> {
        self.needs_a_connection().await?;
        Ok(LogSearchResult {
            hits: vec![],
            total_hits: 0,
            facets: LogFacets {
                level: vec![],
                source: vec![],
                deployment_id: vec![],
            },
            buckets: vec![],
        })
    }

    async fn group(
        &self,
        _: OrganisationId,
        _: LogSearchFilter,
    ) -> Result<Vec<LogSignatureCount>, CoreError> {
        self.needs_a_connection().await?;
        Ok(vec![])
    }

    async fn distinct_fingerprints(
        &self,
        _: OrganisationId,
        _: LogSearchFilter,
    ) -> Result<HashSet<String>, CoreError> {
        Ok(HashSet::new())
    }
}

impl TraceSearchIndex for Index {
    async fn search(
        &self,
        _: OrganisationId,
        _: TraceSearchFilter,
    ) -> Result<TraceSearchResult, CoreError> {
        self.needs_a_connection().await?;
        Ok(TraceSearchResult {
            hits: vec![],
            total_hits: 0,
            facets: TraceFacets {
                service_name: vec![],
                status_code: vec![],
            },
            buckets: vec![],
        })
    }

    async fn trace(&self, _: OrganisationId, trace_id: String) -> Result<TraceDetail, CoreError> {
        self.needs_a_connection().await?;
        Ok(TraceDetail {
            trace_id,
            spans: vec![],
        })
    }
}

#[tokio::test]
async fn a_search_does_not_hold_a_connection() {
    let Some(pool) = pool().await else { return };
    let estate = Estate::new(&pool).await;
    let service = AutharieService::new(pool.clone());
    let window = LogSearchWindow::new(Utc::now() - chrono::Duration::hours(1), Utc::now())
        .expect("a window");
    let logs = SearchLogsCommand {
        organisation_id: estate.id(),
        deployment_id: None,
        window,
        level_floor: LogLevel::Warn,
        text: None,
    };
    let traces = SearchTracesCommand {
        organisation_id: estate.id(),
        deployment_id: None,
        window,
        service_name: None,
        status_code: None,
        text: None,
    };
    let trace = ReadTraceCommand {
        organisation_id: estate.id(),
        trace_id: "abc123".to_string(),
    };

    let index = || Index(pool.clone());
    let outcomes = [
        service
            .search_logs(estate.caller(), logs.clone(), index())
            .await
            .map(drop),
        service
            .group_logs(estate.caller(), logs, index())
            .await
            .map(drop),
        service
            .search_traces(estate.caller(), traces, index())
            .await
            .map(drop),
        service
            .get_trace(estate.caller(), trace, index())
            .await
            .map(drop),
    ];
    estate.forget(&pool).await;

    for outcome in outcomes {
        outcome.expect("answered while the connection is free");
    }
}

async fn find_account(State(pool): State<PgPool>) -> Result<Json<Value>, StatusCode> {
    pool.acquire()
        .await
        .map(|_| Json(json!({ "data": [] })))
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

async fn realm(pool: PgPool) -> RealmAdmin {
    let router = Router::new()
        .route(
            "/realms/master/protocol/openid-connect/token",
            post(|| async { Json(json!({ "access_token": "token" })) }),
        )
        .route(
            "/realms/autharie/users",
            get(find_account).post(|| async {
                Json(json!({ "data": { "id": "new", "email": "new@connections.test" } }))
            }),
        )
        .route(
            "/realms/autharie/login-actions/forgot-password",
            post(|| async { StatusCode::OK }),
        )
        .with_state(pool);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a listener");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move { axum::serve(listener, router).await });

    RealmAdmin {
        base_url: format!("http://{address}"),
        realm: "autharie".to_string(),
        admin_realm: "master".to_string(),
        admin_client_id: "admin-cli".to_string(),
        admin_username: "admin".to_string(),
        admin_password: "secret".to_string(),
    }
}

#[tokio::test]
async fn an_invitation_does_not_hold_a_connection_while_the_realm_answers() {
    let Some(pool) = pool().await else { return };
    let estate = Estate::new(&pool).await;
    let service = AutharieService::new(pool.clone()).administering(Some(realm(pool.clone()).await));

    let issued = service
        .invite(
            estate.caller(),
            estate.id(),
            InvitedEmail::parse("new@connections.test").expect("an address"),
            Vec::new(),
        )
        .await;
    let stored: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM invitations WHERE organisation_id = $1")
            .bind(estate.organisation)
            .fetch_one(&pool)
            .await
            .expect("a count");
    estate.forget(&pool).await;

    assert!(issued.expect("invited").account_created);
    assert_eq!(stored, 1);
}

#[tokio::test]
async fn an_ack_closes_its_stuck_signal_on_the_same_connection() {
    let Some(pool) = pool().await else { return };
    let (dataplane, action) = (Uuid::new_v4(), Uuid::new_v4());
    let herald = format!("herald-{dataplane}");
    sqlx::query(
        "INSERT INTO data_planes \
         (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
          capacity_storage_gib, created_at, updated_at, herald_client_id, herald_subject) \
         VALUES ($1, 'shared', $2, 'active', 8000, 16384, 200, now(), now(), $2, $2)",
    )
    .bind(dataplane)
    .bind(&herald)
    .execute(&pool)
    .await
    .expect("a data plane");
    sqlx::query(
        "INSERT INTO signals \
         (id, kind, subject_kind, subject_action_id, dedup_key, message, opened_at, last_seen_at) \
         VALUES ($1, 'action.stuck', 'action', $1, $2, 'stuck', now(), now())",
    )
    .bind(action)
    .bind(format!("action-stuck-{action}"))
    .execute(&pool)
    .await
    .expect("a signal");

    let acknowledged = AutharieService::new(pool.clone())
        .ack_actions(
            Identity::Client(Client {
                id: herald.clone(),
                client_id: herald,
                roles: Vec::new(),
                scopes: Vec::new(),
                act: None,
            }),
            AckActionsCommand {
                dataplane_id: DataPlaneId(dataplane),
                scope: ActionScope::DataPlane(DataPlaneId(dataplane)),
                published: vec![ActionId(action)],
                failed: Vec::new(),
            },
        )
        .await;
    let closed: bool =
        sqlx::query_scalar("SELECT closed_at IS NOT NULL FROM signals WHERE id = $1")
            .bind(action)
            .fetch_one(&pool)
            .await
            .expect("the signal");
    for (statement, id) in [
        ("DELETE FROM signals WHERE id = $1", action),
        ("DELETE FROM data_planes WHERE id = $1", dataplane),
    ] {
        sqlx::query(statement)
            .bind(id)
            .execute(&pool)
            .await
            .expect("cleanup");
    }

    acknowledged.expect("acknowledged");
    assert!(closed);
}
