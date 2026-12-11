use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    billing::BillingRuntime,
    handlers::{
        billing::selectable_offers::list_selectable_offers_handler,
        platform::offers_catalogue::{
            create_offer_handler, delete_offer_handler, list_platform_offers_handler,
            update_offer_handler,
        },
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::{AutharieService, billing::BillingPeriod};
use autharie_stripe::{StripeConfig, StripePaymentProvider};
use axum::{
    Extension, Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use axum_extra::routing::RouterExt;
use futures::FutureExt;
use httpmock::{Method::POST, Mock, MockServer};
use serde_json::{Value, json};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

const SECRET_KEY: &str = "sk_test_offers_api_0123456789";
const WEBHOOK_SECRET: &str = "whsec_offers_api_0123456789";
const PROVIDER_TEXT: &str = "provider-internal-detail";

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

fn runtime(server: &MockServer) -> BillingRuntime {
    BillingRuntime {
        provider: StripePaymentProvider::new(StripeConfig {
            secret_key: SECRET_KEY.into(),
            webhook_secret: WEBHOOK_SECRET.into(),
            api_base: server.base_url(),
        })
        .expect("a provider"),
        first_period: BillingPeriod::new(2031, 1).expect("a period"),
        return_url: "https://console.test/billing".to_string(),
        vat_rate_bp: 2_000,
    }
}

fn identity(roles: &[&str]) -> Identity {
    Identity::User(User {
        scopes: Vec::new(),
        act: None,
        id: Uuid::new_v4().to_string(),
        username: "offers-api".to_string(),
        email: None,
        name: None,
        roles: roles.iter().map(ToString::to_string).collect(),
    })
}

fn operator() -> Identity {
    identity(&["autharie-operator"])
}

fn member() -> Identity {
    identity(&[])
}

struct Fixture {
    pool: PgPool,
    tag: String,
}

impl Fixture {
    fn code(&self, name: &str) -> String {
        format!("oa-{}-{name}", self.tag)
    }

    fn app(&self, who: Identity, provider: Option<&MockServer>) -> Router {
        Router::new()
            .typed_get(list_platform_offers_handler)
            .typed_post(create_offer_handler)
            .typed_put(update_offer_handler)
            .typed_delete(delete_offer_handler)
            .typed_get(list_selectable_offers_handler)
            .layer(Extension(who))
            .with_state(AppState {
                args: Arc::new(Args::default()),
                service: AutharieService::new(self.pool.clone()),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: provider.map(|server| Arc::new(runtime(server))),
                support: None,
                dataplane_releases: None,
                dump_store: None,
            })
    }

    /// A shared data plane of this scenario, to name in an offer. It is removed with it.
    async fn plane(&self) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO data_planes \
             (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
              capacity_storage_gib, created_at, updated_at) \
             VALUES ($1, 'shared', $2, 'active', 8000, 16384, 200, now(), now())",
        )
        .bind(id)
        .bind(format!("oa-{}", self.tag))
        .execute(&self.pool)
        .await
        .expect("a data plane");

        id
    }

    /// An offer that names a data plane, so it is valid and available.
    async fn create(&self, server: &MockServer, name: &str, price: i64) -> String {
        let code = self.code(name);
        let plane = self.plane().await;
        let (status, body) = call(
            &self.app(operator(), Some(server)),
            Method::POST,
            "/platform/offers",
            Some(json!({
                "code": code, "name": name, "price_minor": price,
                "data_plane_ids": [plane]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");

        code
    }

    async fn listed(&self, code: &str) -> Option<Value> {
        let (status, body) = call(
            &self.app(operator(), None),
            Method::GET,
            "/platform/offers",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");

        json_of(&body)["data"]
            .as_array()
            .expect("a list")
            .iter()
            .find(|offer| offer["code"] == code)
            .cloned()
    }

    async fn legacy_row(&self, name: &str, availability: &str) -> String {
        let code = self.code(name);
        sqlx::query(
            "INSERT INTO billing_tiers \
             (code, name, monthly_price_minor, offer, features, engines, hostings, availability) \
             VALUES ($1, $1, 100, 'standard', '{mfa}', '{ferriskey}', '{shared}', $2)",
        )
        .bind(&code)
        .bind(availability)
        .execute(&self.pool)
        .await
        .expect("a legacy row");

        code
    }

    async fn flag_row(&self, name: &str, offer: &str) -> String {
        let code = self.code(name);
        let plane = self.plane().await;
        sqlx::query(
            "INSERT INTO billing_tiers \
             (code, name, monthly_price_minor, offer, features, engines, hostings, availability, \
              legacy) \
             VALUES ($1, $1, 100, $2, '{mfa}', '{ferriskey}', '{shared}', 'available', false)",
        )
        .bind(&code)
        .bind(offer)
        .execute(&self.pool)
        .await
        .expect("a flag offer row");
        sqlx::query(
            "INSERT INTO billing_tier_data_planes (tier_code, data_plane_id) VALUES ($1, $2)",
        )
        .bind(&code)
        .bind(plane)
        .execute(&self.pool)
        .await
        .expect("a data plane for the offer");

        code
    }

    async fn default_of(&self, key: &str) -> Option<bool> {
        sqlx::query_scalar("SELECT enabled_by_default FROM feature_flags WHERE key = $1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .expect("the default")
    }

    async fn set_default(&self, key: &str, enabled: Option<bool>) {
        match enabled {
            Some(enabled) => sqlx::query(
                "INSERT INTO feature_flags (key, enabled_by_default, updated_at, updated_by) \
                 VALUES ($1, $2, now(), 'the test') \
                 ON CONFLICT (key) DO UPDATE SET enabled_by_default = EXCLUDED.enabled_by_default",
            )
            .bind(key)
            .bind(enabled)
            .execute(&self.pool)
            .await
            .expect("a default"),
            None => sqlx::query("DELETE FROM feature_flags WHERE key = $1")
                .bind(key)
                .execute(&self.pool)
                .await
                .expect("no default"),
        };
    }

    async fn selectable(&self, code: &str) -> bool {
        let (status, body) = call(&self.app(member(), None), Method::GET, "/offers", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        json_of(&body)["data"]
            .as_array()
            .expect("a list")
            .iter()
            .any(|offer| offer["code"] == code)
    }

    async fn subscribe(&self, code: &str) {
        sqlx::query(
            "INSERT INTO billing_subscriptions \
             (id, organisation_id, deployment_id, tier_code, monthly_price_minor, offer, \
              features, starts_at, ends_at) \
             VALUES ($1, $2, $3, $4, 100, 'standard', '{mfa}', now() - interval '1 day', NULL)",
        )
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .bind(code)
        .execute(&self.pool)
        .await
        .expect("a subscription");
    }

    async fn forget(self) {
        let pattern = format!("oa-{}-%", self.tag);
        sqlx::query("DELETE FROM billing_subscriptions WHERE tier_code LIKE $1")
            .bind(&pattern)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM billing_tiers WHERE code LIKE $1")
            .bind(&pattern)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM data_planes WHERE region = $1")
            .bind(format!("oa-{}", self.tag))
            .execute(&self.pool)
            .await
            .expect("cleanup");
    }
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, String) {
    let mut request = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(body) => {
            request = request.header("content-type", "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };

    let response = app
        .clone()
        .oneshot(request.body(body).expect("a request"))
        .await
        .expect("a response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");

    (status, String::from_utf8_lossy(&bytes).into_owned())
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

async fn scenario<F>(body: F)
where
    F: AsyncFnOnce(&Fixture),
{
    let Some(pool) = pool().await else {
        return;
    };
    let fixture = Fixture {
        pool,
        tag: Uuid::new_v4().simple().to_string()[..12].to_string(),
    };

    let outcome = std::panic::AssertUnwindSafe(body(&fixture))
        .catch_unwind()
        .await;
    fixture.forget().await;

    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

fn catalogue(server: &MockServer) -> Catalogue<'_> {
    Catalogue {
        product: server.mock(|when, then| {
            when.method(POST).path("/v1/products");
            then.status(200).json_body(json!({"id": "prod_1"}));
        }),
        price: server.mock(|when, then| {
            when.method(POST).path("/v1/prices");
            then.status(200).json_body(json!({"id": "price_1"}));
        }),
        product_update: server.mock(|when, then| {
            when.method(POST).path("/v1/products/prod_1");
            then.status(200).json_body(json!({"id": "prod_1"}));
        }),
        price_archive: server.mock(|when, then| {
            when.method(POST).path("/v1/prices/price_1");
            then.status(200).json_body(json!({"id": "price_1"}));
        }),
    }
}

struct Catalogue<'a> {
    product: Mock<'a>,
    price: Mock<'a>,
    product_update: Mock<'a>,
    price_archive: Mock<'a>,
}

fn replacing(server: &MockServer) -> Catalogue<'_> {
    Catalogue {
        product: server.mock(|when, then| {
            when.method(POST).path("/v1/products");
            then.status(200).json_body(json!({"id": "prod_9"}));
        }),
        price: server.mock(|when, then| {
            when.method(POST).path("/v1/prices");
            then.status(200).json_body(json!({"id": "price_2"}));
        }),
        product_update: server.mock(|when, then| {
            when.method(POST).path("/v1/products/prod_1");
            then.status(200).json_body(json!({"id": "prod_1"}));
        }),
        price_archive: server.mock(|when, then| {
            when.method(POST).path("/v1/prices/price_1");
            then.status(200).json_body(json!({"id": "price_1"}));
        }),
    }
}

fn catch_all<'a>(server: &'a MockServer, status: u16) -> Mock<'a> {
    server.mock(|when, then| {
        when.matches(|_| true);
        then.status(status)
            .json_body(json!({"error": {"message": PROVIDER_TEXT}}));
    })
}

/// @offer-editor-A1
/// @offer-pricing-A1
#[tokio::test]
async fn a_price_excluding_tax_and_a_vat_rate_are_read_back_as_the_price_including_tax() {
    scenario(async |fixture| {
        let server = MockServer::start();
        catalogue(&server);
        let code = fixture.code("ht");

        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::POST,
            "/platform/offers",
            Some(json!({
                "code": code,
                "name": "Pro HT",
                "price_minor": 1000,
                "vat_rate_bp": 550,
                "unit": "per_deployment_hour"
            })),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED, "{body}");
        let created = json_of(&body)["data"].clone();
        assert_eq!(created["price_minor"], 1000);
        assert_eq!(created["vat_rate_bp"], 550);
        assert_eq!(created["price_including_tax_minor"], 1055);
        assert_eq!(created["unit"], "per_deployment_hour");
    })
    .await;
}

#[tokio::test]
async fn an_operator_creates_an_offer_and_the_provider_holds_one_product_and_one_price() {
    scenario(async |fixture| {
        let server = MockServer::start();
        let provider = catalogue(&server);
        let code = fixture.code("pro");

        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::POST,
            "/platform/offers",
            Some(json!({
                "code": code,
                "name": "Pro",
                "description": "For teams",
                "price_minor": 4900,
                "limits": {"deployments": 3, "mcp_servers": 10},
                "profile": "launch",
                "availability": "hidden"
            })),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED, "{body}");
        let created = json_of(&body)["data"].clone();
        assert_eq!(created["code"], json!(code));
        assert_eq!(created["name"], "Pro");
        assert_eq!(created["description"], "For teams");
        assert_eq!(created["price_minor"], 4900);
        assert_eq!(created["currency"], "EUR");
        assert_eq!(created["unit"], "per_deployment_month");
        assert_eq!(created["price_including_tax_minor"], 4900 + 4900 * 20 / 100);
        assert_eq!(created["vat_rate_bp"], 2000);
        assert_eq!(
            created["limits"],
            json!({
                "deployments": 3,
                "users": null,
                "mcp_servers": 10,
                "policies": null,
                "webhooks": null
            })
        );
        assert_eq!(created["profile"], "launch");
        assert_eq!(created["availability"], "hidden");
        assert_eq!(created["legacy"], false);

        let listed = fixture.listed(&code).await.expect("the offer is listed");
        assert_eq!(listed["name"], "Pro");
        assert_eq!(listed["subscriptions"], 0);
        assert_eq!(provider.product.hits(), 1);
        assert_eq!(provider.price.hits(), 1);
        assert!(!body.to_lowercase().contains("prod_1"), "{body}");
    })
    .await;
}

/// @offer-data-planes-A2
#[tokio::test]
async fn an_offer_without_a_data_plane_is_hidden_invalid_and_cannot_be_made_available() {
    scenario(async |fixture| {
        let server = MockServer::start();
        catalogue(&server);
        let code = fixture.code("nowhere");
        let app = fixture.app(operator(), Some(&server));

        let (status, body) = call(
            &app,
            Method::POST,
            "/platform/offers",
            Some(json!({"code": code, "name": "Nowhere", "price_minor": 1000})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let created = json_of(&body)["data"].clone();
        assert_eq!(created["availability"], "hidden");
        assert_eq!(created["valid"], false);
        assert_eq!(created["data_plane_ids"], json!([]));

        let (status, body) = call(
            &app,
            Method::PUT,
            &format!("/platform/offers/{code}"),
            Some(json!({"availability": "available"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("data plane"), "{body}");

        let plane = fixture.plane().await;
        let (status, body) = call(
            &app,
            Method::PUT,
            &format!("/platform/offers/{code}"),
            Some(json!({"availability": "available", "data_plane_ids": [plane]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let offer = json_of(&body)["data"].clone();
        assert_eq!(offer["valid"], true);
        assert_eq!(offer["availability"], "available");
        assert_eq!(offer["data_plane_ids"], json!([plane]));
    })
    .await;
}

/// @offer-data-planes-A5
#[tokio::test]
async fn an_available_offer_that_lost_its_last_data_plane_is_no_longer_offered() {
    scenario(async |fixture| {
        let server = MockServer::start();
        catalogue(&server);
        let code = fixture.create(&server, "stranded", 100).await;
        let offered = async |fixture: &Fixture| {
            let (_, body) = call(&fixture.app(member(), None), Method::GET, "/offers", None).await;
            json_of(&body)["data"]
                .as_array()
                .expect("a list")
                .iter()
                .any(|offer| offer["code"] == code)
        };
        assert!(offered(fixture).await);

        sqlx::query("DELETE FROM billing_tier_data_planes WHERE tier_code = $1")
            .bind(&code)
            .execute(&fixture.pool)
            .await
            .expect("a data plane gone");

        assert!(!offered(fixture).await, "invalid, so invisible");
        let listed = fixture
            .listed(&code)
            .await
            .expect("still in the back-office");
        assert_eq!(listed["availability"], "available");
        assert_eq!(listed["valid"], false);
    })
    .await;
}

#[tokio::test]
async fn a_minimal_body_gets_the_defaults() {
    scenario(async |fixture| {
        let server = MockServer::start();
        catalogue(&server);
        let code = fixture.create(&server, "basic", 0).await;

        let offer = fixture.listed(&code).await.expect("the offer is listed");

        assert_eq!(offer["unit"], "per_deployment_month");
        assert_eq!(offer["profile"], "free");
        assert_eq!(offer["availability"], "available");
        assert_eq!(offer["description"], Value::Null);
        assert_eq!(offer["price_minor"], 0);
        assert_eq!(
            offer["limits"],
            json!({
                "deployments": null,
                "users": null,
                "mcp_servers": null,
                "policies": null,
                "webhooks": null
            })
        );
    })
    .await;
}

/// @offer-editor-A2
#[tokio::test]
async fn a_new_title_updates_the_provider_product_and_nothing_else() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "pro", 4900).await;

        let server = MockServer::start();
        let provider = replacing(&server);
        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::PUT,
            &format!("/platform/offers/{code}"),
            Some(json!({"name": "Pro 2", "description": "New words"})),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(json_of(&body)["data"]["name"], "Pro 2");
        assert_eq!(provider.product_update.hits(), 1);
        assert_eq!(provider.price.hits(), 0);
        assert_eq!(provider.price_archive.hits(), 0);

        let listed = fixture.listed(&code).await.expect("listed");
        assert_eq!(listed["name"], "Pro 2");
        assert_eq!(listed["description"], "New words");
    })
    .await;
}

/// @offer-editor-A2
#[tokio::test]
async fn a_new_price_creates_a_provider_price_then_archives_the_old_one() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "pro", 4900).await;

        let server = MockServer::start();
        let provider = replacing(&server);
        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::PUT,
            &format!("/platform/offers/{code}"),
            Some(json!({"price_minor": 5900, "limits": {"webhooks": 2}})),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(provider.price.hits(), 1);
        assert_eq!(provider.price_archive.hits(), 1);
        assert_eq!(provider.product_update.hits(), 0);

        let listed = fixture.listed(&code).await.expect("listed");
        assert_eq!(listed["price_minor"], 5900);
        assert_eq!(listed["limits"]["webhooks"], 2);
        assert_eq!(listed["limits"]["deployments"], Value::Null);
    })
    .await;
}

#[tokio::test]
async fn a_null_description_clears_it_and_an_absent_one_keeps_it() {
    scenario(async |fixture| {
        let server = MockServer::start();
        catalogue(&server);
        let code = fixture.code("words");
        let app = fixture.app(operator(), Some(&server));
        let (status, body) = call(
            &app,
            Method::POST,
            "/platform/offers",
            Some(json!({"code": code, "name": "W", "description": "kept", "price_minor": 1})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");

        let path = format!("/platform/offers/{code}");
        let (status, body) = call(
            &app,
            Method::PUT,
            &path,
            Some(json!({"availability": "hidden"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(json_of(&body)["data"]["description"], "kept");

        let (status, body) =
            call(&app, Method::PUT, &path, Some(json!({"description": null}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(json_of(&body)["data"]["description"], Value::Null);
        assert_eq!(
            fixture.listed(&code).await.expect("listed")["description"],
            Value::Null
        );
    })
    .await;
}

/// @offer-editor-A3
#[tokio::test]
async fn deleting_an_unused_offer_archives_the_provider_objects_and_removes_the_row() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "gone", 100).await;

        let server = MockServer::start();
        let provider = replacing(&server);
        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::DELETE,
            &format!("/platform/offers/{code}"),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        assert_eq!(provider.price_archive.hits(), 1);
        assert_eq!(provider.product_update.hits(), 1);
        assert!(fixture.listed(&code).await.is_none());
    })
    .await;
}

/// @offer-editor-A4
#[tokio::test]
async fn deleting_an_offer_with_an_open_subscription_answers_409_with_the_count() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "held", 100).await;
        fixture.subscribe(&code).await;
        fixture.subscribe(&code).await;

        let server = MockServer::start();
        let untouched = catch_all(&server, 200);
        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::DELETE,
            &format!("/platform/offers/{code}"),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(
            json_of(&body)["message"].as_str().unwrap().contains('2'),
            "{body}"
        );
        assert_eq!(untouched.hits(), 0);
        let listed = fixture.listed(&code).await.expect("still listed");
        assert_eq!(listed["subscriptions"], 2);
    })
    .await;
}

/// @offer-editor-A5
#[tokio::test]
async fn a_provider_failure_on_create_answers_502_and_creates_nothing() {
    scenario(async |fixture| {
        let server = MockServer::start();
        catch_all(&server, 500);
        let code = fixture.code("never");

        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::POST,
            "/platform/offers",
            Some(json!({"code": code, "name": "Never", "price_minor": 100})),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
        assert_eq!(json_of(&body)["code"], "E_BAD_GATEWAY");
        assert!(!body.contains(PROVIDER_TEXT), "{body}");
        assert!(fixture.listed(&code).await.is_none());
    })
    .await;
}

/// @offer-editor-A5
#[tokio::test]
async fn a_provider_failure_on_update_answers_502_and_leaves_the_offer_as_it_was() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "steady", 4900).await;

        let server = MockServer::start();
        catch_all(&server, 500);
        let app = fixture.app(operator(), Some(&server));

        for change in [json!({"name": "Renamed"}), json!({"price_minor": 9900})] {
            let (status, body) = call(
                &app,
                Method::PUT,
                &format!("/platform/offers/{code}"),
                Some(change),
            )
            .await;

            assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
            assert!(!body.contains(PROVIDER_TEXT), "{body}");

            let listed = fixture.listed(&code).await.expect("listed");
            assert_eq!(listed["name"], "steady");
            assert_eq!(listed["price_minor"], 4900);
        }
    })
    .await;
}

/// @offer-editor-A5
#[tokio::test]
async fn a_provider_failure_on_delete_answers_502_and_keeps_the_offer() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "kept", 100).await;

        let server = MockServer::start();
        catch_all(&server, 500);
        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::DELETE,
            &format!("/platform/offers/{code}"),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
        assert!(fixture.listed(&code).await.is_some());
    })
    .await;
}

/// @offer-editor-A6
#[tokio::test]
async fn a_caller_without_operate_fleet_is_refused_on_every_write_and_on_the_list() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "guarded", 100).await;

        let server = MockServer::start();
        let untouched = catch_all(&server, 200);
        let app = fixture.app(member(), Some(&server));
        let path = format!("/platform/offers/{code}");

        for (method, uri, body) in [
            (
                Method::POST,
                "/platform/offers".to_string(),
                Some(json!({"code": fixture.code("x"), "name": "X", "price_minor": 1})),
            ),
            (Method::PUT, path.clone(), Some(json!({"name": "Y"}))),
            (Method::DELETE, path.clone(), None),
            (Method::GET, "/platform/offers".to_string(), None),
        ] {
            let (status, text) = call(&app, method.clone(), &uri, body).await;

            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
        }

        assert_eq!(untouched.hits(), 0);
        assert_eq!(
            fixture.listed(&code).await.expect("listed")["name"],
            "guarded"
        );
    })
    .await;
}

/// @offer-editor-A10
#[tokio::test]
async fn any_member_reads_only_the_selectable_editor_offers() {
    scenario(async |fixture| {
        let server = MockServer::start();
        catalogue(&server);
        let open = fixture.create(&server, "open", 100).await;
        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::POST,
            "/platform/offers",
            Some(json!({
                "code": fixture.code("hidden"), "name": "Hidden",
                "price_minor": 100, "availability": "hidden"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let old = fixture.legacy_row("old", "available").await;

        let (status, body) = call(&fixture.app(member(), None), Method::GET, "/offers", None).await;

        assert_eq!(status, StatusCode::OK, "{body}");
        let offers = json_of(&body)["data"].as_array().expect("a list").clone();
        let codes: Vec<&str> = offers
            .iter()
            .map(|offer| offer["code"].as_str().unwrap())
            .collect();
        assert!(codes.contains(&open.as_str()), "{codes:?}");
        assert!(
            !codes.contains(&fixture.code("hidden").as_str()),
            "{codes:?}"
        );
        assert!(!codes.contains(&old.as_str()), "{codes:?}");
        assert!(
            !codes.iter().any(|code| code.starts_with("legacy-")),
            "{codes:?}"
        );
        assert!(offers.iter().all(|offer| offer["legacy"] == false));
        assert!(
            offers
                .iter()
                .all(|offer| offer.get("subscriptions").is_none())
        );
    })
    .await;
}

#[tokio::test]
async fn hiding_an_offer_removes_it_from_the_offers_a_member_reads() {
    scenario(async |fixture| {
        let server = MockServer::start();
        catalogue(&server);
        let code = fixture.create(&server, "shown", 100).await;
        let offered = async |fixture: &Fixture| {
            let (status, body) =
                call(&fixture.app(member(), None), Method::GET, "/offers", None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            json_of(&body)["data"]
                .as_array()
                .expect("a list")
                .iter()
                .any(|offer| offer["code"] == code)
        };
        assert!(offered(fixture).await);

        let path = format!("/platform/offers/{code}");
        let app = fixture.app(operator(), Some(&server));
        let (status, body) = call(
            &app,
            Method::PUT,
            &path,
            Some(json!({"availability": "hidden"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(json_of(&body)["data"]["availability"], "hidden");
        assert!(!offered(fixture).await);

        let (status, body) = call(
            &app,
            Method::PUT,
            &path,
            Some(json!({"availability": "available"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(offered(fixture).await);
    })
    .await;
}

#[tokio::test]
async fn without_billing_the_writes_answer_503_and_the_reads_still_work() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "off", 100).await;
        let app = fixture.app(operator(), None);
        let path = format!("/platform/offers/{code}");

        for (method, uri, body) in [
            (
                Method::POST,
                "/platform/offers".to_string(),
                Some(json!({"code": fixture.code("y"), "name": "Y", "price_minor": 1})),
            ),
            (Method::PUT, path.clone(), Some(json!({"name": "Z"}))),
            (Method::DELETE, path, None),
        ] {
            let (status, text) = call(&app, method.clone(), &uri, body).await;

            assert_eq!(
                status,
                StatusCode::SERVICE_UNAVAILABLE,
                "{method} {uri}: {text}"
            );
        }

        for uri in ["/platform/offers", "/offers"] {
            let (status, text) = call(&app, Method::GET, uri, None).await;

            assert_eq!(status, StatusCode::OK, "{uri}: {text}");
        }
        assert!(fixture.listed(&code).await.is_some());
    })
    .await;
}

#[tokio::test]
async fn a_bad_body_answers_400_naming_the_field() {
    scenario(async |fixture| {
        let server = MockServer::start();
        let untouched = catch_all(&server, 200);
        let app = fixture.app(operator(), Some(&server));
        let good = fixture.code("bad");

        for (field, body) in [
            (
                "name",
                json!({"code": good, "name": "  ", "price_minor": 1}),
            ),
            (
                "price",
                json!({"code": good, "name": "A", "price_minor": -1}),
            ),
            (
                "code",
                json!({"code": "Not A Slug", "name": "A", "price_minor": 1}),
            ),
            (
                "price_minor",
                json!({"code": good, "name": "A", "price_minor": "free"}),
            ),
            ("price_minor", json!({"code": good, "name": "A"})),
            (
                "extra",
                json!({"code": good, "name": "A", "price_minor": 1, "extra": 1}),
            ),
            (
                "description",
                json!({
                    "code": good, "name": "A", "price_minor": 1, "description": "d".repeat(501)
                }),
            ),
            (
                "availability",
                json!({"code": good, "name": "A", "price_minor": 1, "availability": "visible"}),
            ),
        ] {
            let (status, text) = call(&app, Method::POST, "/platform/offers", Some(body)).await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {text}");
            assert!(text.contains(field), "{field}: {text}");
        }

        assert_eq!(untouched.hits(), 0);
        assert!(fixture.listed(&good).await.is_none());
    })
    .await;
}

#[tokio::test]
async fn an_update_cannot_carry_a_code_or_a_bad_value() {
    scenario(async |fixture| {
        let first = MockServer::start();
        catalogue(&first);
        let code = fixture.create(&first, "fixed", 100).await;
        let server = MockServer::start();
        let untouched = catch_all(&server, 200);
        let app = fixture.app(operator(), Some(&server));
        let path = format!("/platform/offers/{code}");

        for (field, body) in [
            ("code", json!({"code": "other"})),
            ("profile", json!({"profile": "scale"})),
            ("unit", json!({"unit": "per_deployment_month"})),
            ("name", json!({"name": ""})),
            ("price", json!({"price_minor": -5})),
            ("availability", json!({"availability": "visible"})),
        ] {
            let (status, text) = call(&app, Method::PUT, &path, Some(body)).await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {text}");
            assert!(text.contains(field), "{field}: {text}");
        }

        assert_eq!(untouched.hits(), 0);
    })
    .await;
}

#[tokio::test]
async fn an_unknown_code_is_a_404() {
    scenario(async |fixture| {
        let server = MockServer::start();
        let untouched = catch_all(&server, 200);
        let app = fixture.app(operator(), Some(&server));

        for (method, body) in [
            (Method::PUT, Some(json!({"name": "A"}))),
            (Method::DELETE, None),
        ] {
            for code in [fixture.code("missing"), "Not%20A%20Slug".to_string()] {
                let (status, text) = call(
                    &app,
                    method.clone(),
                    &format!("/platform/offers/{code}"),
                    body.clone(),
                )
                .await;

                assert_eq!(status, StatusCode::NOT_FOUND, "{method} {code}: {text}");
            }
        }

        assert_eq!(untouched.hits(), 0);
    })
    .await;
}

#[tokio::test]
async fn a_duplicate_code_is_a_409_and_the_provider_is_not_called_again() {
    scenario(async |fixture| {
        let server = MockServer::start();
        let provider = catalogue(&server);
        let code = fixture.create(&server, "twice", 100).await;

        let (status, body) = call(
            &fixture.app(operator(), Some(&server)),
            Method::POST,
            "/platform/offers",
            Some(json!({"code": code, "name": "Again", "price_minor": 200})),
        )
        .await;

        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(provider.product.hits(), 1);
        assert_eq!(
            fixture.listed(&code).await.expect("listed")["name"],
            "twice"
        );
    })
    .await;
}

#[tokio::test]
async fn a_legacy_offer_cannot_be_edited_or_deleted() {
    scenario(async |fixture| {
        let code = fixture.legacy_row("legacy", "hidden").await;
        let server = MockServer::start();
        let untouched = catch_all(&server, 200);
        let app = fixture.app(operator(), Some(&server));
        let path = format!("/platform/offers/{code}");

        let (status, body) = call(&app, Method::PUT, &path, Some(json!({"name": "New"}))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");

        let (status, body) = call(&app, Method::DELETE, &path, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");

        assert_eq!(untouched.hits(), 0);
        let listed = fixture.listed(&code).await.expect("listed");
        assert_eq!(listed["legacy"], true);
        assert_eq!(listed["name"], json!(code));
    })
    .await;
}

/// @offer-editor-A13
#[test]
fn the_openapi_document_names_the_payment_provider_only_in_its_signature_header() {
    let document = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../openapi.json"),
    )
    .expect("the committed document");

    assert!(
        !document
            .replace("Stripe-Signature", "")
            .to_lowercase()
            .contains("stripe")
    );
    assert!(document.contains("\"/platform/offers/{code}\""));
    assert!(document.contains("\"/offers\""));
}

/// @spec-offers-4
#[tokio::test]
async fn the_public_offer_list_omits_a_flag_offer_whose_default_is_off() {
    scenario(async |fixture| {
        let launch = fixture.flag_row("launch", "launch").await;
        let standard = fixture.flag_row("plain", "standard").await;
        let previous = fixture.default_of("offer_launch").await;

        fixture.set_default("offer_launch", Some(false)).await;
        let hidden = fixture.selectable(&launch).await;
        let plain_hidden = fixture.selectable(&standard).await;

        fixture.set_default("offer_launch", Some(true)).await;
        let shown = fixture.selectable(&launch).await;

        fixture.set_default("offer_launch", previous).await;

        assert!(!hidden, "off by default");
        assert!(plain_hidden, "a plan offer is always listed");
        assert!(shown, "on by default");
    })
    .await;
}
