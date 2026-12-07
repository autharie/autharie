use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    billing::BillingRuntime,
    handlers::deployments::{
        create_deployment::create_deployment_handler, delete_deployment::delete_deployment_handler,
        subscription::put_subscription_handler,
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::{
    AutharieService,
    dataplane::{
        ports::DataPlaneService,
        value_objects::{Capacity, CreateDataplaneCommand, DataPlaneAllocation, Region},
    },
};
use autharie_stripe::{StripeConfig, StripePaymentProvider};
use axum::{
    Extension, Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use axum_extra::routing::RouterExt;
use futures::FutureExt;
use httpmock::prelude::*;
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, pool::PoolConnection, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

const GATEWAY: &str = "203.0.113.7";
const DOMAIN: &str = "tenants.autharie.test";
const LOCK: i64 = 232_232;
const SECRET_KEY: &str = "sk_test_billing_provider_0123456789";
const WEBHOOK_SECRET: &str = "whsec_billing_provider_0123456789";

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

async fn a_user(pool: &PgPool, id: Uuid) {
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'billing', $3)")
        .bind(id)
        .bind(format!("{id}@billing-lifecycle.test"))
        .bind(id.to_string())
        .execute(pool)
        .await
        .expect("a user");
}

async fn an_organisation(pool: &PgPool, id: Uuid, owner: Uuid, plan: &str, max_instances: i32) {
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'billing', $2, $3, 'active', $4, $5, 2, 1, now(), now())",
    )
    .bind(id)
    .bind(format!("bl-{id}"))
    .bind(owner)
    .bind(plan)
    .bind(max_instances)
    .execute(pool)
    .await
    .expect("an organisation");
}

struct Installation {
    pool: PgPool,
    tag: String,
    operator: Uuid,
    owner: Uuid,
    organisation: Uuid,
    region: String,
    release: String,
}

fn billing_runtime(api_base: String) -> BillingRuntime {
    BillingRuntime {
        provider: StripePaymentProvider::new(StripeConfig {
            secret_key: SECRET_KEY.into(),
            webhook_secret: WEBHOOK_SECRET.into(),
            api_base,
        })
        .expect("a provider"),
        first_period: autharie_core::billing::BillingPeriod::new(2031, 1).expect("a period"),
        return_url: "https://console.test/billing".to_string(),
    }
}

impl Installation {
    async fn seed(pool: PgPool) -> Self {
        let installation = Self {
            pool,
            tag: Uuid::new_v4().simple().to_string()[..12].to_string(),
            operator: Uuid::new_v4(),
            owner: Uuid::new_v4(),
            organisation: Uuid::new_v4(),
            region: format!("billing-pv-{}", Uuid::new_v4()),
            release: format!("0.9.{}", Uuid::new_v4().as_u128() as u32 % 1_000_000),
        };
        let pool = &installation.pool;

        a_user(pool, installation.operator).await;
        a_user(pool, installation.owner).await;
        an_organisation(
            pool,
            installation.organisation,
            installation.owner,
            "starter",
            5,
        )
        .await;
        sqlx::query(
            "INSERT INTO releases (kind, version, status, risk) \
             VALUES ('ferriskey', $1, 'available', 'none')",
        )
        .bind(&installation.release)
        .execute(pool)
        .await
        .expect("a release");

        installation
    }

    fn service(&self, billing: Option<&BillingRuntime>) -> AutharieService {
        AutharieService::new(self.pool.clone())
            .with_domain(Some(DOMAIN.to_string()))
            .with_provider_billing(billing.map(|runtime| runtime.provider.clone()))
    }

    async fn serve_region(&self) {
        let registered = self
            .service(None)
            .create_dataplane(
                operator(self.operator),
                CreateDataplaneCommand {
                    region: Region::new(self.region.clone()),
                    allocation: DataPlaneAllocation::Shared,
                    capacity: Capacity::new(64_000, 131_072, 2_000).expect("a capacity"),
                },
            )
            .await
            .expect("a shared data plane");
        sqlx::query(
            "UPDATE data_planes SET status = 'active', last_seen_at = now(), \
             herald_client_id = $2, herald_subject = $3, gateway_address = $4 WHERE id = $1",
        )
        .bind(registered.dataplane.id.0)
        .bind(format!("herald-{}", registered.dataplane.id.0))
        .bind(Uuid::new_v4().to_string())
        .bind(GATEWAY)
        .execute(&self.pool)
        .await
        .expect("a data plane that reports");
    }

    fn app(&self, billing: Option<&BillingRuntime>) -> Router {
        let mut args = Args::default();
        args.dataplane.default_region = self.region.clone();

        Router::new()
            .typed_post(create_deployment_handler)
            .typed_delete(delete_deployment_handler)
            .typed_put(put_subscription_handler)
            .layer(Extension(user(self.owner)))
            .with_state(AppState {
                args: Arc::new(args),
                service: self.service(billing),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                dataplane_releases: None,
            })
    }

    fn deployments(&self) -> String {
        format!("/organisations/{}/deployments", self.organisation)
    }

    fn deployment(&self, deployment: Uuid) -> String {
        format!("{}/{deployment}", self.deployments())
    }

    async fn create(&self, billing: Option<&BillingRuntime>, tier: &str) -> (StatusCode, Value) {
        call(
            &self.app(billing),
            Method::POST,
            &self.deployments(),
            Some(json!({
                "name": format!("pv-{}", &Uuid::new_v4().simple().to_string()[..12]),
                "kind": "ferriskey",
                "version": self.release,
                "environment": "production",
                "offer": "standard",
                "tier": tier,
            })),
        )
        .await
    }

    async fn created(&self, billing: Option<&BillingRuntime>, tier: &str) -> Uuid {
        let (status, created) = self.create(billing, tier).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid")
    }

    async fn change(
        &self,
        billing: Option<&BillingRuntime>,
        deployment: Uuid,
        tier: &str,
    ) -> (StatusCode, Value) {
        call(
            &self.app(billing),
            Method::PUT,
            &format!("{}/subscription", self.deployment(deployment)),
            Some(json!({ "tier": tier })),
        )
        .await
    }

    async fn remove(&self, billing: Option<&BillingRuntime>, deployment: Uuid) -> StatusCode {
        call(
            &self.app(billing),
            Method::DELETE,
            &self.deployment(deployment),
            None,
        )
        .await
        .0
    }

    async fn account(&self, payment_method: &str) {
        sqlx::query(
            "INSERT INTO billing_accounts \
             (organisation_id, name, email, address_line1, postal_code, city, country, \
              provider_customer_id, payment_method) \
             VALUES ($1, 'Billing', 'billing@acme.test', '1 rue de la Paix', '75002', \
                     'Paris', 'FR', 'cus_1', $2)",
        )
        .bind(self.organisation)
        .bind(payment_method)
        .execute(&self.pool)
        .await
        .expect("a billing account");
    }

    async fn tier(&self, name: &str, price: i64) -> String {
        let code = format!("pv-{}-{name}", self.tag);
        let catalogue = (price > 0).then(|| (format!("prod_{code}"), format!("price_{code}")));
        sqlx::query(
            "INSERT INTO billing_tiers \
             (code, name, monthly_price_minor, offer, features, engines, hostings, availability, \
              legacy, provider_product_id, provider_price_id) \
             VALUES ($1, $1, $2, 'standard', '{mfa}', '{ferriskey}', '{shared}', 'available', \
                     false, $3, $4)",
        )
        .bind(&code)
        .bind(price)
        .bind(catalogue.as_ref().map(|(product, _)| product))
        .bind(catalogue.as_ref().map(|(_, price)| price))
        .execute(&self.pool)
        .await
        .expect("a tier");

        code
    }

    fn price_of(code: &str) -> String {
        format!("price_{code}")
    }

    async fn items_of(&self, deployment: Uuid) -> Vec<Option<String>> {
        sqlx::query_scalar(
            "SELECT provider_item_id FROM billing_subscriptions \
             WHERE deployment_id = $1 ORDER BY starts_at",
        )
        .bind(deployment)
        .fetch_all(&self.pool)
        .await
        .expect("the subscriptions")
    }

    async fn subscription_of_account(&self) -> Option<String> {
        sqlx::query_scalar(
            "SELECT provider_subscription_id FROM billing_accounts WHERE organisation_id = $1",
        )
        .bind(self.organisation)
        .fetch_one(&self.pool)
        .await
        .expect("the account")
    }

    async fn deployments_count(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM deployments WHERE organisation_id = $1")
            .bind(self.organisation)
            .fetch_one(&self.pool)
            .await
            .expect("count")
    }

    async fn subscriptions_count(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM billing_subscriptions WHERE organisation_id = $1")
            .bind(self.organisation)
            .fetch_one(&self.pool)
            .await
            .expect("count")
    }

    async fn forget(&self) {
        for statement in [
            "DELETE FROM billing_subscriptions WHERE organisation_id = $1",
            "DELETE FROM actions WHERE deployment_id IN \
             (SELECT id FROM deployments WHERE organisation_id = $1)",
            "DELETE FROM backup_schedules WHERE deployment_id IN \
             (SELECT id FROM deployments WHERE organisation_id = $1)",
            "DELETE FROM deployments WHERE organisation_id = $1",
            "DELETE FROM billing_accounts WHERE organisation_id = $1",
            "DELETE FROM organisations WHERE id = $1",
        ] {
            sqlx::query(statement)
                .bind(self.organisation)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
        for statement in [
            "DELETE FROM actions WHERE dataplane_id IN \
             (SELECT id FROM data_planes WHERE region LIKE $1 || '%')",
            "DELETE FROM data_planes WHERE region LIKE $1 || '%'",
        ] {
            sqlx::query(statement)
                .bind(&self.region)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
        sqlx::query("DELETE FROM billing_tiers WHERE code LIKE 'pv-' || $1 || '-%'")
            .bind(&self.tag)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM releases WHERE kind = 'ferriskey' AND version = $1")
            .bind(&self.release)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        for id in [self.operator, self.owner] {
            sqlx::query("DELETE FROM users WHERE id = $1")
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
    }
}

fn user(sub: Uuid) -> Identity {
    Identity::User(User {
        scopes: Vec::new(),
        act: None,
        id: sub.to_string(),
        username: "billing".to_string(),
        email: None,
        name: None,
        roles: vec![],
    })
}

fn operator(sub: Uuid) -> Identity {
    Identity::User(User {
        scopes: Vec::new(),
        act: None,
        id: sub.to_string(),
        username: "billing".to_string(),
        email: None,
        name: None,
        roles: vec!["autharie-operator".to_string()],
    })
}

async fn call(app: &Router, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
        .expect("a request");

    let response = app.clone().oneshot(request).await.expect("a response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);

    (status, value)
}

async fn scenario<F>(body: F)
where
    F: AsyncFnOnce(&Installation),
{
    let Some(pool) = pool().await else {
        return;
    };
    let mut lock: PoolConnection<Postgres> = pool.acquire().await.expect("a connection");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK)
        .execute(&mut *lock)
        .await
        .expect("the billing lock");
    let installation = Installation::seed(pool).await;

    let outcome = std::panic::AssertUnwindSafe(body(&installation))
        .catch_unwind()
        .await;
    installation.forget().await;
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK)
        .execute(&mut *lock)
        .await
        .expect("the billing lock is released");

    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

fn amount_of(price: &str) -> i64 {
    if price.ends_with("-scale") {
        9900
    } else {
        4900
    }
}

/// The provider is asked for the catalogue price an item is built from.
fn price_known(server: &MockServer) {
    for (name, amount) in [("-pro", 4900), ("-scale", 9900)] {
        server.mock(move |when, then| {
            when.method(GET)
                .path_contains("/v1/prices/")
                .path_contains(name);
            then.status(200)
                .json_body(json!({"product": "prod_x", "currency": "eur", "unit_amount": amount}));
        });
    }
}

fn subscription_created<'a>(server: &'a MockServer, price: &str) -> httpmock::Mock<'a> {
    price_known(server);
    let amount = amount_of(price).to_string();
    server.mock(move |when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .x_www_form_urlencoded_tuple("customer", "cus_1")
            .x_www_form_urlencoded_tuple("items[0][price_data][unit_amount]", amount);
        then.status(200).json_body(json!({
            "id": "sub_1",
            "status": "active",
            "items": {"data": [{"id": "si_1"}]}
        }));
    })
}

fn nothing_sent(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.any_request();
        then.status(500);
    })
}

#[tokio::test]
async fn a_paid_deployment_creates_the_subscription_and_stores_its_item() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.account("valid").await;
        let tier = installation.tier("pro", 4900).await;
        let server = MockServer::start();
        let runtime = billing_runtime(server.base_url());
        let created = subscription_created(&server, &Installation::price_of(&tier));

        let deployment = installation.created(Some(&runtime), &tier).await;

        created.assert_hits(1);
        assert_eq!(
            installation.items_of(deployment).await,
            vec![Some("si_1".to_string())]
        );
        assert_eq!(
            installation.subscription_of_account().await,
            Some("sub_1".to_string())
        );
    })
    .await;
}

#[tokio::test]
async fn a_second_paid_deployment_adds_an_item_to_the_same_subscription() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.account("valid").await;
        let tier = installation.tier("pro", 4900).await;
        let server = MockServer::start();
        let runtime = billing_runtime(server.base_url());
        let created = subscription_created(&server, &Installation::price_of(&tier));
        installation.created(Some(&runtime), &tier).await;

        let added = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/subscription_items")
                .x_www_form_urlencoded_tuple("subscription", "sub_1")
                .x_www_form_urlencoded_tuple("price_data[unit_amount]", "4900")
                .x_www_form_urlencoded_tuple("proration_behavior", "always_invoice");
            then.status(200).json_body(json!({"id": "si_2"}));
        });
        let second = installation.created(Some(&runtime), &tier).await;

        created.assert_hits(1);
        added.assert_hits(1);
        assert_eq!(
            installation.items_of(second).await,
            vec![Some("si_2".to_string())]
        );
    })
    .await;
}

#[tokio::test]
async fn a_free_offer_never_reaches_the_provider() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.account("valid").await;
        let tier = installation.tier("free", 0).await;
        let server = MockServer::start();
        let runtime = billing_runtime(server.base_url());
        let unexpected = nothing_sent(&server);

        let deployment = installation.created(Some(&runtime), &tier).await;

        unexpected.assert_hits(0);
        assert_eq!(installation.items_of(deployment).await, vec![None]);
    })
    .await;
}

#[tokio::test]
async fn a_paid_deployment_without_a_payment_method_is_refused_before_the_provider() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.account("missing").await;
        let tier = installation.tier("pro", 4900).await;
        let server = MockServer::start();
        let runtime = billing_runtime(server.base_url());
        let unexpected = nothing_sent(&server);

        let (status, refused) = installation.create(Some(&runtime), &tier).await;

        assert!(status.is_client_error(), "{status} {refused}");
        unexpected.assert_hits(0);
        assert_eq!(installation.deployments_count().await, 0);
        assert_eq!(installation.subscriptions_count().await, 0);
    })
    .await;
}

#[tokio::test]
async fn a_provider_failure_leaves_no_deployment_and_no_subscription() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.account("valid").await;
        let tier = installation.tier("pro", 4900).await;

        for (answered, kind, expected) in [
            (500, "api_error", StatusCode::BAD_GATEWAY),
            (402, "card_error", StatusCode::PAYMENT_REQUIRED),
        ] {
            let server = MockServer::start();
            let runtime = billing_runtime(server.base_url());
            price_known(&server);
            server.mock(|when, then| {
                when.method(POST).path("/v1/subscriptions");
                then.status(answered).json_body(json!({
                    "error": {"type": kind, "code": "card_declined"}
                }));
            });

            let (status, body) = installation.create(Some(&runtime), &tier).await;

            assert_eq!(status, expected, "{answered}: {body}");
            assert_eq!(installation.deployments_count().await, 0, "{answered}");
            assert_eq!(installation.subscriptions_count().await, 0, "{answered}");
            assert_eq!(installation.subscription_of_account().await, None);
        }
    })
    .await;
}

#[tokio::test]
async fn changing_the_tier_swaps_the_price_removes_the_item_or_adds_one() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.account("valid").await;
        let pro = installation.tier("pro", 4900).await;
        let scale = installation.tier("scale", 9900).await;
        let free = installation.tier("free", 0).await;
        let server = MockServer::start();
        let runtime = billing_runtime(server.base_url());
        subscription_created(&server, &Installation::price_of(&pro));
        let deployment = installation.created(Some(&runtime), &pro).await;

        let swapped = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/subscription_items/si_1")
                .x_www_form_urlencoded_tuple("price_data[unit_amount]", "9900")
                .x_www_form_urlencoded_tuple("proration_behavior", "always_invoice");
            then.status(200).json_body(json!({"id": "si_1"}));
        });
        let (status, body) = installation
            .change(Some(&runtime), deployment, &scale)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        swapped.assert_hits(1);

        let removed = server.mock(|when, then| {
            when.method(DELETE).path("/v1/subscription_items/si_1");
            then.status(200)
                .json_body(json!({"id": "si_1", "deleted": true}));
        });
        let (status, body) = installation.change(Some(&runtime), deployment, &free).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        removed.assert_hits(1);

        let added = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/subscription_items")
                .x_www_form_urlencoded_tuple("price_data[unit_amount]", "4900");
            then.status(200).json_body(json!({"id": "si_3"}));
        });
        let (status, body) = installation.change(Some(&runtime), deployment, &pro).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        added.assert_hits(1);

        assert_eq!(
            installation.items_of(deployment).await,
            vec![
                Some("si_1".to_string()),
                Some("si_1".to_string()),
                None,
                Some("si_3".to_string())
            ]
        );
    })
    .await;
}

#[tokio::test]
async fn deleting_a_deployment_removes_its_item() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.account("valid").await;
        let tier = installation.tier("pro", 4900).await;
        let server = MockServer::start();
        let runtime = billing_runtime(server.base_url());
        subscription_created(&server, &Installation::price_of(&tier));
        let deployment = installation.created(Some(&runtime), &tier).await;
        let removed = server.mock(|when, then| {
            when.method(DELETE)
                .path("/v1/subscription_items/si_1")
                .query_param("proration_behavior", "create_prorations");
            then.status(200)
                .json_body(json!({"id": "si_1", "deleted": true}));
        });

        let status = installation.remove(Some(&runtime), deployment).await;

        assert_eq!(status, StatusCode::OK);
        removed.assert_hits(1);
    })
    .await;
}

#[tokio::test]
async fn with_billing_disabled_nothing_is_sent() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.account("valid").await;
        let tier = installation.tier("pro", 4900).await;
        let server = MockServer::start();
        let unexpected = nothing_sent(&server);

        let deployment = installation.created(None, &tier).await;
        let changed = installation.tier("scale", 9900).await;
        let (status, body) = installation.change(None, deployment, &changed).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(installation.remove(None, deployment).await, StatusCode::OK);

        unexpected.assert_hits(0);
    })
    .await;
}
