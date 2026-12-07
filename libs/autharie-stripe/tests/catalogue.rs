mod common;

use std::sync::Mutex;

use autharie_domain::CoreError;
use autharie_domain::billing::{
    BillingError, BillingUnit, CatalogueOffer, CatalogueRefs, Money, PaymentCatalogue,
    ProviderPriceId, ProviderProductId, TierCode,
};
use autharie_stripe::STRIPE_API_VERSION;
use common::{SECRET_KEY, provider};
use httpmock::prelude::*;
use serde_json::json;

fn offer(price: i64, description: Option<&str>) -> CatalogueOffer {
    CatalogueOffer {
        code: TierCode::parse("pro").unwrap(),
        name: "Pro".to_string(),
        description: description.map(str::to_string),
        price: Money::from_minor(price),
        price_excluding_tax: Money::from_minor(price),
        vat_rate_bp: 0,
        unit: BillingUnit::PerDeploymentMonth,
    }
}

fn refs() -> CatalogueRefs {
    CatalogueRefs {
        product: ProviderProductId::new("prod_1"),
        price: ProviderPriceId::new("price_1"),
    }
}

fn provider_failure(error: CoreError) {
    assert!(
        matches!(error, CoreError::Billing(BillingError::Provider { .. })),
        "expected a provider failure, got {error:?}"
    );
}

fn first(trail: &Mutex<Vec<&'static str>>, step: &str) -> usize {
    trail
        .lock()
        .unwrap()
        .iter()
        .position(|seen| *seen == step)
        .unwrap()
}

static REPLACE_TRAIL: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
static ARCHIVE_TRAIL: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

#[tokio::test]
async fn creating_an_offer_posts_the_product_then_the_price_and_returns_both_ids() {
    let server = MockServer::start();
    let product = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/products")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Idempotency-Key", "offer:pro:product")
            .x_www_form_urlencoded_tuple("name", "Pro")
            .x_www_form_urlencoded_tuple("description", "For teams")
            .x_www_form_urlencoded_tuple("metadata[offer_code]", "pro");
        then.status(200).json_body(json!({"id": "prod_1"}));
    });
    let price = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/prices")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header(
                "Idempotency-Key",
                "offer:pro:price:4900:4900:0:per_deployment_month",
            )
            .x_www_form_urlencoded_tuple("product", "prod_1")
            .x_www_form_urlencoded_tuple("currency", "eur")
            .x_www_form_urlencoded_tuple("unit_amount", "4900")
            .x_www_form_urlencoded_tuple("recurring[interval]", "month")
            .x_www_form_urlencoded_tuple("metadata[offer_code]", "pro");
        then.status(200).json_body(json!({"id": "price_1"}));
    });

    let created = provider(&server)
        .create_offer(&offer(4900, Some("For teams")))
        .await
        .unwrap();

    assert_eq!(created, refs());
    product.assert();
    price.assert();
}

#[tokio::test]
async fn a_missing_description_is_not_sent_on_creation() {
    let server = MockServer::start();
    let product = server.mock(|when, then| {
        when.method(POST).path("/v1/products").matches(|request| {
            let body =
                String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).into_owned();
            !body.contains("description")
        });
        then.status(200).json_body(json!({"id": "prod_1"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/prices");
        then.status(200).json_body(json!({"id": "price_1"}));
    });

    provider(&server)
        .create_offer(&offer(4900, None))
        .await
        .unwrap();

    product.assert();
}

#[tokio::test]
async fn creating_twice_the_same_offer_sends_the_same_idempotency_keys() {
    let server = MockServer::start();
    let product = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/products")
            .header("Idempotency-Key", "offer:pro:product");
        then.status(200).json_body(json!({"id": "prod_1"}));
    });
    let price = server.mock(|when, then| {
        when.method(POST).path("/v1/prices").header(
            "Idempotency-Key",
            "offer:pro:price:4900:4900:0:per_deployment_month",
        );
        then.status(200).json_body(json!({"id": "price_1"}));
    });
    let provider = provider(&server);

    let first = provider.create_offer(&offer(4900, None)).await.unwrap();
    let second = provider.create_offer(&offer(4900, None)).await.unwrap();

    assert_eq!(first, second);
    assert_eq!(product.hits(), 2);
    assert_eq!(price.hits(), 2);
}

#[tokio::test]
async fn a_zero_price_is_mirrored_with_a_zero_amount() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/products");
        then.status(200).json_body(json!({"id": "prod_1"}));
    });
    let price = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/prices")
            .header(
                "Idempotency-Key",
                "offer:pro:price:0:0:0:per_deployment_month",
            )
            .x_www_form_urlencoded_tuple("unit_amount", "0");
        then.status(200).json_body(json!({"id": "price_0"}));
    });

    let created = provider(&server)
        .create_offer(&offer(0, None))
        .await
        .unwrap();

    assert_eq!(created.price.as_str(), "price_0");
    price.assert();
}

#[tokio::test]
async fn a_failing_product_stops_the_creation_before_the_price() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/products");
        then.status(500);
    });
    let price = server.mock(|when, then| {
        when.method(POST).path("/v1/prices");
        then.status(200).json_body(json!({"id": "price_1"}));
    });

    let error = provider(&server)
        .create_offer(&offer(4900, None))
        .await
        .unwrap_err();

    provider_failure(error);
    assert_eq!(price.hits(), 0);
}

#[tokio::test]
async fn a_failing_price_fails_the_creation() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/products");
        then.status(200).json_body(json!({"id": "prod_1"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/prices");
        then.status(400)
            .json_body(json!({"error": {"type": "invalid_request_error"}}));
    });

    let error = provider(&server)
        .create_offer(&offer(4900, None))
        .await
        .unwrap_err();

    provider_failure(error);
}

#[tokio::test]
async fn updating_the_details_posts_the_name_and_the_description() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/products/prod_1")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .x_www_form_urlencoded_tuple("name", "Pro plus")
            .x_www_form_urlencoded_tuple("description", "More room");
        then.status(200).json_body(json!({"id": "prod_1"}));
    });

    provider(&server)
        .update_details(&refs(), "Pro plus", Some("More room"))
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn an_absent_description_clears_the_provider_one() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/products/prod_1")
            .x_www_form_urlencoded_tuple("name", "Pro")
            .x_www_form_urlencoded_tuple("description", "");
        then.status(200).json_body(json!({"id": "prod_1"}));
    });

    provider(&server)
        .update_details(&refs(), "Pro", None)
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn a_failing_details_update_is_an_error() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/products/prod_1");
        then.status(404);
    });

    let error = provider(&server)
        .update_details(&refs(), "Pro", None)
        .await
        .unwrap_err();

    provider_failure(error);
}

#[tokio::test]
async fn replacing_the_price_creates_the_new_one_before_deactivating_the_old_one() {
    let server = MockServer::start();
    let created = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/prices")
            .header(
                "Idempotency-Key",
                "offer:pro:price:price_1:5900:5900:0:per_deployment_month",
            )
            .x_www_form_urlencoded_tuple("product", "prod_1")
            .x_www_form_urlencoded_tuple("currency", "eur")
            .x_www_form_urlencoded_tuple("unit_amount", "5900")
            .x_www_form_urlencoded_tuple("recurring[interval]", "month")
            .x_www_form_urlencoded_tuple("metadata[offer_code]", "pro")
            .matches(|request| {
                if request.path == "/v1/prices" {
                    REPLACE_TRAIL.lock().unwrap().push("create");
                }
                true
            });
        then.status(200).json_body(json!({"id": "price_2"}));
    });
    let archived = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/prices/price_1")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .x_www_form_urlencoded_tuple("active", "false")
            .matches(|request| {
                if request.path == "/v1/prices/price_1" {
                    REPLACE_TRAIL.lock().unwrap().push("archive");
                }
                true
            });
        then.status(200).json_body(json!({"id": "price_1"}));
    });

    let replaced = provider(&server)
        .replace_price(&refs(), &offer(5900, None))
        .await
        .unwrap();

    assert_eq!(replaced.as_str(), "price_2");
    created.assert();
    archived.assert();
    assert!(first(&REPLACE_TRAIL, "create") < first(&REPLACE_TRAIL, "archive"));
}

#[tokio::test]
async fn the_old_price_is_kept_when_the_new_one_cannot_be_created() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/prices");
        then.status(503);
    });
    let archived = server.mock(|when, then| {
        when.method(POST).path("/v1/prices/price_1");
        then.status(200).json_body(json!({"id": "price_1"}));
    });

    let error = provider(&server)
        .replace_price(&refs(), &offer(5900, None))
        .await
        .unwrap_err();

    provider_failure(error);
    assert_eq!(archived.hits(), 0);
}

#[tokio::test]
async fn a_failing_deactivation_of_the_old_price_is_an_error() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/prices");
        then.status(200).json_body(json!({"id": "price_2"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/prices/price_1");
        then.status(500);
    });

    let error = provider(&server)
        .replace_price(&refs(), &offer(5900, None))
        .await
        .unwrap_err();

    provider_failure(error);
}

#[tokio::test]
async fn archiving_an_offer_deactivates_the_price_then_the_product() {
    let server = MockServer::start();
    let price = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/prices/price_1")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .x_www_form_urlencoded_tuple("active", "false")
            .matches(|request| {
                if request.path == "/v1/prices/price_1" {
                    ARCHIVE_TRAIL.lock().unwrap().push("price");
                }
                true
            });
        then.status(200).json_body(json!({"id": "price_1"}));
    });
    let product = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/products/prod_1")
            .x_www_form_urlencoded_tuple("active", "false")
            .matches(|request| {
                if request.path == "/v1/products/prod_1" {
                    ARCHIVE_TRAIL.lock().unwrap().push("product");
                }
                true
            });
        then.status(200).json_body(json!({"id": "prod_1"}));
    });
    let delete = server.mock(|when, then| {
        when.method(DELETE);
        then.status(200);
    });

    provider(&server).archive_offer(&refs()).await.unwrap();

    price.assert();
    product.assert();
    assert_eq!(delete.hits(), 0);
    assert!(first(&ARCHIVE_TRAIL, "price") < first(&ARCHIVE_TRAIL, "product"));
}

#[tokio::test]
async fn a_failing_price_deactivation_leaves_the_product_active() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/prices/price_1");
        then.status(500);
    });
    let product = server.mock(|when, then| {
        when.method(POST).path("/v1/products/prod_1");
        then.status(200).json_body(json!({"id": "prod_1"}));
    });

    let error = provider(&server).archive_offer(&refs()).await.unwrap_err();

    provider_failure(error);
    assert_eq!(product.hits(), 0);
}

#[tokio::test]
async fn a_failing_product_deactivation_is_an_error() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/prices/price_1");
        then.status(200).json_body(json!({"id": "price_1"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/products/prod_1");
        then.status(400);
    });

    let error = provider(&server).archive_offer(&refs()).await.unwrap_err();

    provider_failure(error);
}

fn priced_on(unit: BillingUnit) -> CatalogueOffer {
    CatalogueOffer {
        unit,
        ..offer(1000, None)
    }
}

/// @offer-pricing-A6
#[tokio::test]
async fn the_price_is_monthly_including_tax_and_keeps_the_price_excluding_tax_beside_it() {
    for (unit, label) in [
        (BillingUnit::PerDeploymentHour, "hour"),
        (BillingUnit::PerDeploymentDay, "day"),
        (BillingUnit::PerDeploymentWeek, "week"),
    ] {
        let server = MockServer::start();
        let product = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/products")
                .x_www_form_urlencoded_tuple("unit_label", label)
                .x_www_form_urlencoded_tuple("metadata[unit]", unit.as_str());
            then.status(200).json_body(json!({"id": "prod_1"}));
        });
        let price = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/prices")
                .x_www_form_urlencoded_tuple("tax_behavior", "inclusive")
                .x_www_form_urlencoded_tuple("metadata[unit]", unit.as_str())
                .x_www_form_urlencoded_tuple("recurring[interval]", "month");
            then.status(200).json_body(json!({"id": "price_1"}));
        });

        provider(&server)
            .create_offer(&priced_on(unit))
            .await
            .unwrap();

        product.assert();
        price.assert();
    }
}

/// @offer-pricing-A6
#[tokio::test]
async fn the_provider_shows_the_price_the_customer_pays_with_the_tax_apart() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/products");
        then.status(200).json_body(json!({"id": "prod_1"}));
    });
    let price = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/prices")
            .x_www_form_urlencoded_tuple("unit_amount", "12000")
            .x_www_form_urlencoded_tuple("tax_behavior", "inclusive")
            .x_www_form_urlencoded_tuple("metadata[price_excluding_tax]", "10000")
            .x_www_form_urlencoded_tuple("metadata[vat_rate_bp]", "2000");
        then.status(200).json_body(json!({"id": "price_1"}));
    });

    provider(&server)
        .create_offer(&CatalogueOffer {
            price: Money::from_minor(12_000),
            price_excluding_tax: Money::from_minor(10_000),
            vat_rate_bp: 2_000,
            ..offer(12_000, None)
        })
        .await
        .unwrap();

    price.assert();
}
