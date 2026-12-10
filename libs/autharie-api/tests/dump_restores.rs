use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::{
        dataplanes::report_dump_restore::report_dump_restore_handler,
        deployments::dumps::{list_dumps_handler, restore_dump_handler},
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::{
    ArchiveConfig, AutharieService, CoreError, DataPlaneConfig,
    backups::{
        BucketName, ObjectStoreError, StoreEncryption,
        dumps::{Dump, DumpName, DumpRestoreStatus, DumpStore},
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
};
use axum::{
    Extension, Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use axum_extra::routing::RouterExt;
use chrono::{TimeZone, Utc};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

const VIEW_INSTANCES: i64 = 1 << 2;
const VIEW_BACKUPS: i64 = 1 << 16;
const MANAGE_BACKUPS: i64 = 1 << 17;
const NIGHTLY: &str = "20261020T023117Z";
const EARLIER: &str = "20261019T023104Z";
const BUCKET: &str = "dump-restores-archives";

struct FakeStore {
    dumps: Vec<Dump>,
}

impl FakeStore {
    fn holding(names: &[&str]) -> Self {
        Self {
            dumps: names
                .iter()
                .map(|name| {
                    let name = DumpName::new(name).expect("a dump name");
                    Dump {
                        taken_at: name.taken_at(),
                        name,
                        size_bytes: 1_024,
                    }
                })
                .collect(),
        }
    }
}

impl DumpStore for FakeStore {
    async fn list_dumps(&self, _: &DeploymentId) -> Result<Vec<Dump>, ObjectStoreError> {
        Ok(self.dumps.clone())
    }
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

struct Env {
    pool: PgPool,
    organisation: Uuid,
    other_organisation: Uuid,
    owner: Uuid,
    manager: Uuid,
    lister: Uuid,
    bystander: Uuid,
    stranger: Uuid,
    dataplane: Uuid,
    herald: Uuid,
    other_dataplane: Uuid,
    other_herald: Uuid,
    free: Uuid,
    standard: Uuid,
    stopped: Uuid,
}

impl Env {
    async fn new(pool: PgPool) -> Self {
        let env = Self {
            pool,
            organisation: Uuid::new_v4(),
            other_organisation: Uuid::new_v4(),
            owner: Uuid::new_v4(),
            manager: Uuid::new_v4(),
            lister: Uuid::new_v4(),
            bystander: Uuid::new_v4(),
            stranger: Uuid::new_v4(),
            dataplane: Uuid::new_v4(),
            herald: Uuid::new_v4(),
            other_dataplane: Uuid::new_v4(),
            other_herald: Uuid::new_v4(),
            free: Uuid::new_v4(),
            standard: Uuid::new_v4(),
            stopped: Uuid::new_v4(),
        };

        for user in [
            env.owner,
            env.manager,
            env.lister,
            env.bystander,
            env.stranger,
        ] {
            sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'dumps', $3)")
                .bind(user)
                .bind(format!("{user}@dump-restores.test"))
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
            .bind(format!("dr-{organisation}"))
            .bind(env.owner)
            .execute(&env.pool)
            .await
            .expect("an organisation");
        }
        for (dataplane, herald) in [
            (env.dataplane, &env.herald),
            (env.other_dataplane, &env.other_herald),
        ] {
            sqlx::query(
                "INSERT INTO data_planes \
                 (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
                  capacity_storage_gib, created_at, updated_at, herald_client_id, herald_subject) \
                 VALUES ($1, 'shared', $2, 'active', 8000, 16384, 200, now(), now(), $3, $4)",
            )
            .bind(dataplane)
            .bind(format!("dr-{dataplane}"))
            .bind(format!("herald-{dataplane}"))
            .bind(herald.to_string())
            .execute(&env.pool)
            .await
            .expect("a data plane");
        }

        env.deployment(env.free, "free", "successful").await;
        env.deployment(env.standard, "standard", "successful").await;
        env.deployment(env.stopped, "free", "stopped").await;

        env.member(env.manager, MANAGE_BACKUPS).await;
        env.member(env.lister, VIEW_BACKUPS).await;
        env.member(env.bystander, VIEW_INSTANCES).await;
        env
    }

    async fn deployment(&self, id: Uuid, offer: &str, status: &str) {
        sqlx::query(
            "INSERT INTO deployments \
             (id, organisation_id, dataplane_id, name, kind, status, namespace, version, \
              cpu_millis, memory_mib, storage_gib, created_by, created_at, updated_at, \
              hostname_slug, offer) \
             VALUES ($1, $2, $3, $4, 'ferriskey', $5, $4, '26.0.0', 500, 1024, 1, $6, now(), \
                     now(), $4, $7)",
        )
        .bind(id)
        .bind(self.organisation)
        .bind(self.dataplane)
        .bind(format!("dr-{id}"))
        .bind(status)
        .bind(self.owner)
        .bind(offer)
        .execute(&self.pool)
        .await
        .expect("a deployment");
    }

    async fn member(&self, user: Uuid, permissions: i64) {
        let member = Uuid::new_v4();
        let role = Uuid::new_v4();
        sqlx::query("INSERT INTO members (id, user_id, organisation_id) VALUES ($1, $2, $3)")
            .bind(member)
            .bind(user)
            .bind(self.organisation)
            .execute(&self.pool)
            .await
            .expect("a member");
        sqlx::query(
            "INSERT INTO roles (id, name, permissions, organisation_id) VALUES ($1, $2, $3, $4)",
        )
        .bind(role)
        .bind(format!("dumps-{permissions}"))
        .bind(permissions)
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
            (
                "DELETE FROM deployments WHERE organisation_id = $1",
                self.organisation,
            ),
            ("DELETE FROM organisations WHERE id = $1", self.organisation),
            (
                "DELETE FROM organisations WHERE id = $1",
                self.other_organisation,
            ),
            ("DELETE FROM data_planes WHERE id = $1", self.dataplane),
            (
                "DELETE FROM data_planes WHERE id = $1",
                self.other_dataplane,
            ),
            ("DELETE FROM users WHERE id = $1", self.owner),
            ("DELETE FROM users WHERE id = $1", self.manager),
            ("DELETE FROM users WHERE id = $1", self.lister),
            ("DELETE FROM users WHERE id = $1", self.bystander),
            ("DELETE FROM users WHERE id = $1", self.stranger),
        ] {
            sqlx::query(statement)
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
    }

    fn service_with_bucket(&self, bucket: Option<&str>) -> AutharieService {
        AutharieService::with_config(
            self.pool.clone(),
            DataPlaneConfig {
                heartbeat_window: chrono::Duration::seconds(60),
                provisioning_timeout: chrono::Duration::minutes(10),
                deleted_retention: chrono::Duration::days(7),
            },
            ArchiveConfig {
                bucket: bucket.map(|name| BucketName::new(name).expect("a bucket")),
                encryption: StoreEncryption::Managed,
            },
        )
    }

    fn service(&self) -> AutharieService {
        self.service_with_bucket(Some(BUCKET))
    }

    fn app(&self, identity: Identity) -> Router {
        Router::new()
            .typed_get(list_dumps_handler)
            .typed_post(restore_dump_handler)
            .typed_post(report_dump_restore_handler)
            .layer(Extension(identity))
            .with_state(AppState {
                args: Arc::new(Args::default()),
                service: self.service(),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                support: None,
                dataplane_releases: None,
                dump_store: None,
            })
    }

    async fn restore(
        &self,
        deployment: Uuid,
        dump: &str,
        store: &FakeStore,
        by: Uuid,
    ) -> Result<autharie_core::backups::dumps::DumpRestore, CoreError> {
        self.service()
            .restore_dump(
                user(by),
                OrganisationId(self.organisation),
                DeploymentId(deployment),
                DumpName::new(dump)?,
                Some(store),
            )
            .await
    }

    async fn report(&self, identity: Identity, dataplane: Uuid, body: Value) -> StatusCode {
        call(
            &self.app(identity),
            Method::POST,
            &format!(
                "/dataplanes/{dataplane}/deployments/{}/dump-restore",
                self.free
            ),
            Some(body.to_string()),
        )
        .await
        .0
    }

    async fn restores(&self, deployment: Uuid) -> Vec<(String, Option<String>, bool)> {
        sqlx::query_as(
            "SELECT status, reason, finished_at IS NOT NULL FROM dump_restores \
             WHERE deployment_id = $1 ORDER BY requested_at",
        )
        .bind(deployment)
        .fetch_all(&self.pool)
        .await
        .expect("the restores")
    }

    async fn actions(&self, deployment: Uuid) -> Vec<(String, Value)> {
        sqlx::query_as(
            "SELECT action_type, payload FROM actions \
             WHERE deployment_id = $1 AND action_type = 'deployment.restore_dump' \
             ORDER BY created_at",
        )
        .bind(deployment)
        .fetch_all(&self.pool)
        .await
        .expect("the actions")
    }

    async fn audited(&self, action: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE organisation_id = $1 AND action = $2",
        )
        .bind(self.organisation)
        .bind(action)
        .fetch_one(&self.pool)
        .await
        .expect("the audit log")
    }
}

fn user(sub: Uuid) -> Identity {
    Identity::User(User {
        id: sub.to_string(),
        username: "dumps".to_string(),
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

macro_rules! env_or_skip {
    () => {
        match pool().await {
            Some(pool) => Env::new(pool).await,
            None => return,
        }
    };
}

#[tokio::test]
async fn a_member_who_manages_backups_restores_a_dump_and_the_data_plane_is_told() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[EARLIER, NIGHTLY]);

    let restore = env
        .restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("accepted");

    assert_eq!(restore.status, DumpRestoreStatus::Requested);
    assert_eq!(restore.dump.as_str(), NIGHTLY);

    let actions = env.actions(env.free).await;
    assert_eq!(actions.len(), 1);
    let payload = &actions[0].1;
    assert_eq!(payload["dump_restore"]["id"], restore.id.to_string());
    assert_eq!(
        payload["dump_restore"]["requested_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp_micros()),
        Some(restore.requested_at.timestamp_micros())
    );
    assert_eq!(
        payload["dump_restore"]["key"],
        format!("dumps/{}/{NIGHTLY}.dump", env.free)
    );
    assert_eq!(payload["deployment_id"], env.free.to_string());
    assert_eq!(payload["database"], "shared");
    assert!(payload["archive"].is_object());
    assert_eq!(env.audited("deployment.dump.restore_requested").await, 1);

    env.forget().await;
}

#[tokio::test]
async fn a_second_request_while_one_is_in_flight_is_refused() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY]);

    env.restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("accepted");
    let second = env.restore(env.free, NIGHTLY, &store, env.manager).await;

    assert!(matches!(second, Err(CoreError::DumpRestoreInFlight { .. })));
    assert_eq!(env.actions(env.free).await.len(), 1);

    env.forget().await;
}

#[tokio::test]
async fn a_deployment_with_a_database_of_its_own_is_refused() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY]);

    let refused = env
        .restore(env.standard, NIGHTLY, &store, env.manager)
        .await;

    assert!(matches!(
        refused,
        Err(CoreError::DeploymentNotOnSharedDatabase { .. })
    ));

    env.forget().await;
}

#[tokio::test]
async fn a_deployment_that_is_not_running_is_refused() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY]);

    let refused = env.restore(env.stopped, NIGHTLY, &store, env.manager).await;

    assert!(matches!(
        refused,
        Err(CoreError::DeploymentNotRunning { .. })
    ));

    env.forget().await;
}

#[tokio::test]
async fn a_dump_the_store_does_not_hold_is_not_found() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[EARLIER]);

    let refused = env.restore(env.free, NIGHTLY, &store, env.manager).await;

    assert!(matches!(refused, Err(CoreError::DumpNotFound { .. })));
    assert!(env.restores(env.free).await.is_empty());

    env.forget().await;
}

#[tokio::test]
async fn an_installation_with_no_bucket_refuses_with_a_conflict() {
    let env = env_or_skip!();

    let refused = env
        .service()
        .restore_dump::<FakeStore>(
            user(env.manager),
            OrganisationId(env.organisation),
            DeploymentId(env.free),
            DumpName::new(NIGHTLY).expect("a name"),
            None,
        )
        .await;
    assert!(matches!(refused, Err(CoreError::NoArchiveBucket)));

    let (status, body) = call(
        &env.app(user(env.manager)),
        Method::POST,
        &format!(
            "/organisations/{}/deployments/{}/dumps/{NIGHTLY}/restore",
            env.organisation, env.free
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    env.forget().await;
}

#[tokio::test]
async fn a_name_that_is_not_a_dump_is_a_bad_request_and_a_foreign_deployment_is_not_found() {
    let env = env_or_skip!();
    let app = env.app(user(env.manager));
    let restore = |organisation: Uuid, dump: &str| {
        format!(
            "/organisations/{organisation}/deployments/{}/dumps/{dump}/restore",
            env.free
        )
    };

    let (status, body) = call(
        &app,
        Method::POST,
        &restore(env.organisation, "latest"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _) = call(
        &env.app(user(env.owner)),
        Method::POST,
        &restore(env.other_organisation, NIGHTLY),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    env.forget().await;
}

#[tokio::test]
async fn a_member_without_the_permission_is_forbidden() {
    let env = env_or_skip!();

    for by in [env.lister, env.bystander, env.stranger] {
        let (status, body) = call(
            &env.app(user(by)),
            Method::POST,
            &format!(
                "/organisations/{}/deployments/{}/dumps/{NIGHTLY}/restore",
                env.organisation, env.free
            ),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }

    let store = FakeStore::holding(&[NIGHTLY]);
    let refused = env.restore(env.free, NIGHTLY, &store, env.lister).await;
    assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));
    assert!(env.restores(env.free).await.is_empty());

    env.forget().await;
}

#[tokio::test]
async fn listing_needs_the_right_to_see_backups_and_answers_empty_without_a_store() {
    let env = env_or_skip!();
    let uri = format!(
        "/organisations/{}/deployments/{}/dumps",
        env.organisation, env.free
    );

    let (status, listed) = call(&env.app(user(env.lister)), Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["data"], json!([]));
    assert_eq!(listed["restore"], Value::Null);

    let (status, _) = call(&env.app(user(env.bystander)), Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    env.forget().await;
}

#[tokio::test]
async fn a_listing_names_the_dumps_newest_first_and_the_latest_restore() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY, EARLIER]);
    let service = env.service();

    let (dumps, restore) = service
        .list_dumps(
            user(env.lister),
            OrganisationId(env.organisation),
            DeploymentId(env.free),
            Some(&store),
        )
        .await
        .expect("a listing");
    assert_eq!(dumps.len(), 2);
    assert_eq!(restore, None);

    env.restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("accepted");

    let (_, restore) = service
        .list_dumps(
            user(env.lister),
            OrganisationId(env.organisation),
            DeploymentId(env.free),
            Some(&store),
        )
        .await
        .expect("a listing");
    assert_eq!(
        restore.expect("a restore").status,
        DumpRestoreStatus::Requested
    );

    let (dumps, _) = service
        .list_dumps(
            user(env.lister),
            OrganisationId(env.organisation),
            DeploymentId(env.standard),
            Some(&store),
        )
        .await
        .expect("a listing");
    assert!(dumps.is_empty());

    let (_, body) = call(
        &env.app(user(env.lister)),
        Method::GET,
        &format!(
            "/organisations/{}/deployments/{}/dumps",
            env.organisation, env.free
        ),
        None,
    )
    .await;
    assert_eq!(body["restore"]["status"], "requested");
    assert_eq!(body["restore"]["dump"], NIGHTLY);
    assert!(body["restore"]["id"].is_string());
    assert!(body["restore"]["requested_at"].is_string());

    env.forget().await;
}

#[tokio::test]
async fn the_data_plane_reporting_success_settles_the_restore_and_frees_the_slot() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY]);
    let restore = env
        .restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("accepted");

    let status = env
        .report(
            user(env.herald),
            env.dataplane,
            json!({ "outcome": "dump_restore_succeeded", "restore_id": restore.id }),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        env.restores(env.free).await,
        vec![("succeeded".to_string(), None, true)]
    );
    assert_eq!(env.audited("deployment.dump.restored").await, 1);

    env.restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("a new one can be requested");

    env.forget().await;
}

#[tokio::test]
async fn a_failure_keeps_its_reason() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY]);
    let restore = env
        .restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("accepted");

    let status = env
        .report(
            user(env.herald),
            env.dataplane,
            json!({
                "outcome": "dump_restore_failed",
                "reason": "pg_restore exited 1",
                "restore_id": restore.id,
            }),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        env.restores(env.free).await,
        vec![(
            "failed".to_string(),
            Some("pg_restore exited 1".to_string()),
            true
        )]
    );
    assert_eq!(env.audited("deployment.dump.restore_failed").await, 1);

    env.forget().await;
}

#[tokio::test]
async fn a_report_about_another_restore_leaves_the_one_in_flight_alone() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY]);
    env.restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("accepted");

    let status = env
        .report(
            user(env.herald),
            env.dataplane,
            json!({ "outcome": "dump_restore_succeeded", "restore_id": Uuid::new_v4() }),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        env.restores(env.free).await,
        vec![("requested".to_string(), None, false)]
    );
    assert_eq!(env.audited("deployment.dump.restored").await, 0);

    env.forget().await;
}

#[tokio::test]
async fn a_report_that_names_no_restore_is_refused() {
    let env = env_or_skip!();

    let status = env
        .report(
            user(env.herald),
            env.dataplane,
            json!({ "outcome": "dump_restore_succeeded" }),
        )
        .await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    env.forget().await;
}

#[tokio::test]
async fn a_report_with_nothing_in_flight_changes_nothing() {
    let env = env_or_skip!();

    let status = env
        .report(
            user(env.herald),
            env.dataplane,
            json!({
                "outcome": "dump_restore_failed",
                "reason": "late",
                "restore_id": Uuid::new_v4(),
            }),
        )
        .await;

    assert_eq!(status, StatusCode::OK);
    assert!(env.restores(env.free).await.is_empty());
    assert_eq!(env.audited("deployment.dump.restore_failed").await, 0);

    env.forget().await;
}

#[tokio::test]
async fn an_unknown_outcome_is_a_bad_request() {
    let env = env_or_skip!();

    let status = env
        .report(
            user(env.herald),
            env.dataplane,
            json!({ "outcome": "exploded", "restore_id": Uuid::new_v4() }),
        )
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);

    env.forget().await;
}

#[tokio::test]
async fn another_data_planes_herald_is_refused() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY]);
    let restore = env
        .restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("accepted");

    let speaking_for_itself = env
        .report(
            user(env.other_herald),
            env.other_dataplane,
            json!({ "outcome": "dump_restore_succeeded", "restore_id": restore.id }),
        )
        .await;
    let speaking_for_another = env
        .report(
            user(env.other_herald),
            env.dataplane,
            json!({ "outcome": "dump_restore_succeeded", "restore_id": restore.id }),
        )
        .await;
    let a_person = env
        .report(
            user(env.manager),
            env.dataplane,
            json!({ "outcome": "dump_restore_succeeded", "restore_id": restore.id }),
        )
        .await;

    assert_eq!(speaking_for_itself, StatusCode::FORBIDDEN);
    assert_eq!(speaking_for_another, StatusCode::FORBIDDEN);
    assert_ne!(a_person, StatusCode::OK);
    assert_eq!(
        env.restores(env.free).await,
        vec![("requested".to_string(), None, false)]
    );

    env.forget().await;
}

#[tokio::test]
async fn a_request_the_data_plane_never_answered_is_failed_on_the_next_listing() {
    let env = env_or_skip!();
    let store = FakeStore::holding(&[NIGHTLY]);
    env.restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("accepted");

    let stale = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
    sqlx::query("UPDATE dump_restores SET requested_at = $2 WHERE deployment_id = $1")
        .bind(env.free)
        .bind(stale)
        .execute(&env.pool)
        .await
        .expect("an old request");

    let (_, restore) = env
        .service()
        .list_dumps(
            user(env.lister),
            OrganisationId(env.organisation),
            DeploymentId(env.free),
            Some(&store),
        )
        .await
        .expect("a listing");

    let restore = restore.expect("a restore");
    assert_eq!(restore.status, DumpRestoreStatus::Failed);
    assert_eq!(
        restore.reason.as_deref(),
        Some("the data plane did not answer within two hours")
    );
    assert!(restore.finished_at.is_some());

    env.restore(env.free, NIGHTLY, &store, env.manager)
        .await
        .expect("the slot is free again");

    env.forget().await;
}
