use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::{
        billing::account::get_billing_account_handler,
        platform::billing_cadence::{
            get_tenant_billing_cadence_handler, set_tenant_billing_cadence_handler,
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
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

const VIEW_BILLING: i64 = 1 << 12;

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

struct Installation {
    pool: PgPool,
    organisation: Uuid,
    operator: Uuid,
    reader: Uuid,
    bystander: Uuid,
}

impl Installation {
    async fn seed(pool: PgPool) -> Self {
        let installation = Self {
            pool,
            organisation: Uuid::new_v4(),
            operator: Uuid::new_v4(),
            reader: Uuid::new_v4(),
            bystander: Uuid::new_v4(),
        };

        for (id, label) in [
            (installation.operator, "operator"),
            (installation.reader, "reader"),
            (installation.bystander, "bystander"),
        ] {
            sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, $3, $4)")
                .bind(id)
                .bind(format!("{id}@cadence-api.test"))
                .bind(label)
                .bind(id.to_string())
                .execute(&installation.pool)
                .await
                .expect("a user");
        }

        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, 'Cadence Api', $2, $3, 'active', 'starter', 5, 10, 1, now(), now())",
        )
        .bind(installation.organisation)
        .bind(format!("ca-{}", installation.organisation))
        .bind(installation.reader)
        .execute(&installation.pool)
        .await
        .expect("an organisation");

        let member = Uuid::new_v4();
        let role = Uuid::new_v4();
        sqlx::query("INSERT INTO members (id, user_id, organisation_id) VALUES ($1, $2, $3)")
            .bind(member)
            .bind(installation.reader)
            .bind(installation.organisation)
            .execute(&installation.pool)
            .await
            .expect("a member");
        sqlx::query(
            "INSERT INTO roles (id, name, permissions, organisation_id) VALUES ($1, $2, $3, $4)",
        )
        .bind(role)
        .bind(format!("role-{role}"))
        .bind(VIEW_BILLING)
        .bind(installation.organisation)
        .execute(&installation.pool)
        .await
        .expect("a role");
        sqlx::query("INSERT INTO member_roles (member_id, role_id) VALUES ($1, $2)")
            .bind(member)
            .bind(role)
            .execute(&installation.pool)
            .await
            .expect("a grant");

        sqlx::query(
            "INSERT INTO billing_accounts \
             (organisation_id, name, email, address_line1, postal_code, city, country) \
             VALUES ($1, 'Acme', 'billing@acme.test', '1 rue de la Paix', '75002', 'Paris', 'FR')",
        )
        .bind(installation.organisation)
        .execute(&installation.pool)
        .await
        .expect("a billing account");

        installation
    }

    async fn forget(&self) {
        for statement in [
            "DELETE FROM audit_log WHERE organisation_id = $1",
            "DELETE FROM billing_cadences WHERE organisation_id = $1",
            "DELETE FROM billing_accounts WHERE organisation_id = $1",
            "DELETE FROM member_roles WHERE member_id IN \
             (SELECT id FROM members WHERE organisation_id = $1)",
            "DELETE FROM members WHERE organisation_id = $1",
            "DELETE FROM roles WHERE organisation_id = $1",
            "DELETE FROM organisations WHERE id = $1",
        ] {
            sqlx::query(statement)
                .bind(self.organisation)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
        sqlx::query("DELETE FROM users WHERE id = ANY($1)")
            .bind(vec![self.operator, self.reader, self.bystander])
            .execute(&self.pool)
            .await
            .expect("cleanup");
    }

    fn app(&self, user: Uuid, operator: bool) -> Router {
        Router::new()
            .typed_get(get_tenant_billing_cadence_handler)
            .typed_put(set_tenant_billing_cadence_handler)
            .typed_get(get_billing_account_handler)
            .layer(Extension(Identity::User(User {
                scopes: Vec::new(),
                act: None,
                id: user.to_string(),
                username: "cadence-api".to_string(),
                email: None,
                name: None,
                roles: if operator {
                    vec!["autharie-operator".to_string()]
                } else {
                    vec![]
                },
            })))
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

    fn cadence_uri(&self) -> String {
        format!(
            "/platform/organisations/{}/billing-cadence",
            self.organisation
        )
    }

    async fn audit_entries(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_log \
             WHERE organisation_id = $1 AND action = 'organisation.billing_cadence.scheduled'",
        )
        .bind(self.organisation)
        .fetch_one(&self.pool)
        .await
        .expect("the trail")
    }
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

    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// @spec-cadence-12
#[tokio::test]
async fn staff_with_the_right_switch_a_cadence_once_audited_and_everyone_else_is_refused() {
    let Some(pool) = pool().await else {
        return;
    };
    let installation = Installation::seed(pool).await;
    let uri = installation.cadence_uri();
    let body = || Some(json!({ "cadence": "hourly" }));

    let (without_right, _) = call(
        &installation.app(installation.bystander, false),
        Method::PUT,
        &uri,
        body(),
    )
    .await;
    let trail_after_refusal = installation.audit_entries().await;

    let staff = installation.app(installation.operator, true);
    let (with_right, answer) = call(&staff, Method::PUT, &uri, body()).await;
    let trail_after_switch = installation.audit_entries().await;

    let (unknown_organisation, _) = call(
        &staff,
        Method::PUT,
        &format!("/platform/organisations/{}/billing-cadence", Uuid::new_v4()),
        body(),
    )
    .await;
    let (unknown_cadence, _) = call(
        &staff,
        Method::PUT,
        &uri,
        Some(json!({ "cadence": "weekly" })),
    )
    .await;
    let trail_at_the_end = installation.audit_entries().await;

    installation.forget().await;

    assert_eq!(without_right, StatusCode::FORBIDDEN);
    assert_eq!(trail_after_refusal, 0);
    assert_eq!(with_right, StatusCode::OK, "{answer}");
    assert_eq!(trail_after_switch, 1);
    assert_eq!(unknown_organisation, StatusCode::NOT_FOUND);
    assert_eq!(unknown_cadence, StatusCode::BAD_REQUEST);
    assert_eq!(trail_at_the_end, 1);
}

/// @spec-cadence-10
#[tokio::test]
async fn the_backoffice_shows_the_cadence_in_force_and_the_switch_pending_from_next_month() {
    let Some(pool) = pool().await else {
        return;
    };
    let installation = Installation::seed(pool).await;
    sqlx::query(
        "INSERT INTO billing_cadences (organisation_id, cadence, effective_from) \
         VALUES ($1, 'hourly', '2000-01')",
    )
    .bind(installation.organisation)
    .execute(&installation.pool)
    .await
    .expect("an hourly organisation");
    let staff = installation.app(installation.operator, true);

    let (_, before) = call(&staff, Method::GET, &installation.cadence_uri(), None).await;
    let (status, switched) = call(
        &staff,
        Method::PUT,
        &installation.cadence_uri(),
        Some(json!({ "cadence": "monthly" })),
    )
    .await;
    let (_, read_back) = call(&staff, Method::GET, &installation.cadence_uri(), None).await;
    let next = chrono::Utc::now().date_naive() + chrono::Months::new(1);

    installation.forget().await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(before, json!({ "current": "hourly", "next": null }));
    assert_eq!(switched, read_back);
    assert_eq!(read_back["current"], "hourly");
    assert_eq!(read_back["next"]["cadence"], "monthly");
    assert_eq!(
        read_back["next"]["from"],
        next.format("%Y-%m").to_string().as_str()
    );
}

#[tokio::test]
async fn the_customer_account_names_the_cadence_in_force() {
    let Some(pool) = pool().await else {
        return;
    };
    let installation = Installation::seed(pool).await;
    let uri = format!(
        "/organisations/{}/billing/account",
        installation.organisation
    );
    let customer = installation.app(installation.reader, false);

    let (_, monthly) = call(&customer, Method::GET, &uri, None).await;
    sqlx::query(
        "INSERT INTO billing_cadences (organisation_id, cadence, effective_from) \
         VALUES ($1, 'hourly', '2000-01')",
    )
    .bind(installation.organisation)
    .execute(&installation.pool)
    .await
    .expect("an hourly organisation");
    let (_, hourly) = call(&customer, Method::GET, &uri, None).await;

    installation.forget().await;

    assert_eq!(monthly["cadence"], "monthly");
    assert_eq!(hourly["cadence"], "hourly");
}
