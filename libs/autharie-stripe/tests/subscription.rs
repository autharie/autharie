mod common;

use autharie_domain::CoreError;
use autharie_domain::billing::ports::PaymentProvider;
use autharie_domain::billing::{
    BillingError, BillingPeriod, InvoiceState, ItemRef, Money, PaymentSubscriptions,
    ProviderCustomerId, ProviderEventKind, ProviderInvoiceId, ProviderPriceId,
    ProviderSubscriptionId, ProviderSubscriptionItemId,
};
use autharie_domain::deployments::DeploymentId;
use autharie_stripe::STRIPE_API_VERSION;
use chrono::{TimeZone, Utc};
use common::{SECRET_KEY, WEBHOOK_SECRET, provider};
use hmac::{Hmac, Mac};
use httpmock::prelude::*;
use serde_json::{Value, json};
use sha2::Sha256;
use uuid::Uuid;

fn deployment() -> DeploymentId {
    DeploymentId(Uuid::from_u128(0xd1))
}

fn customer() -> ProviderCustomerId {
    ProviderCustomerId::parse("cus_1").unwrap()
}

fn price() -> ProviderPriceId {
    ProviderPriceId::new("price_1")
}

fn item() -> ItemRef {
    ItemRef {
        subscription: ProviderSubscriptionId::parse("sub_1").unwrap(),
        item: ProviderSubscriptionItemId::parse("si_1").unwrap(),
    }
}

fn price_known(server: &MockServer) {
    server.mock(|when, then| {
        when.method(GET).path("/v1/prices/price_1");
        then.status(200)
            .json_body(json!({"product": "prod_1", "currency": "eur", "unit_amount": 4900}));
    });
}

fn error_body(kind: &str, code: &str) -> Value {
    json!({"error": {"type": kind, "code": code, "message": "do not echo this"}})
}

#[tokio::test]
async fn the_first_deployment_creates_the_subscription_and_returns_its_item() {
    let server = MockServer::start();
    price_known(&server);
    let created = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscriptions")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header("Idempotency-Key", format!("sub:{}:add", deployment()))
            .x_www_form_urlencoded_tuple("customer", "cus_1")
            .x_www_form_urlencoded_tuple("collection_method", "charge_automatically")
            .x_www_form_urlencoded_tuple("items[0][price_data][product]", "prod_1")
            .x_www_form_urlencoded_tuple("items[0][price_data][currency]", "eur")
            .x_www_form_urlencoded_tuple("items[0][price_data][unit_amount]", "4900")
            .x_www_form_urlencoded_tuple("items[0][price_data][recurring][interval]", "month")
            .x_www_form_urlencoded_tuple(
                "items[0][metadata][deployment_id]",
                deployment().to_string(),
            )
            .x_www_form_urlencoded_tuple("payment_behavior", "error_if_incomplete")
            .x_www_form_urlencoded_tuple("proration_behavior", "create_prorations");
        then.status(200).json_body(json!({
            "id": "sub_9",
            "status": "active",
            "items": {"data": [{"id": "si_9"}]}
        }));
    });

    let added = provider(&server)
        .add_deployment(&customer(), None, deployment(), &price())
        .await
        .unwrap();

    created.assert();
    assert_eq!(added.subscription.as_str(), "sub_9");
    assert_eq!(added.item.as_str(), "si_9");
}

#[tokio::test]
async fn a_later_deployment_adds_an_item_to_the_existing_subscription() {
    let server = MockServer::start();
    price_known(&server);
    let created = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items")
            .header("Idempotency-Key", format!("sub:{}:add", deployment()))
            .x_www_form_urlencoded_tuple("subscription", "sub_1")
            .x_www_form_urlencoded_tuple("price_data[product]", "prod_1")
            .x_www_form_urlencoded_tuple("price_data[currency]", "eur")
            .x_www_form_urlencoded_tuple("price_data[unit_amount]", "4900")
            .x_www_form_urlencoded_tuple("price_data[recurring][interval]", "month")
            .x_www_form_urlencoded_tuple("metadata[deployment_id]", deployment().to_string())
            .x_www_form_urlencoded_tuple("proration_behavior", "create_prorations")
            .x_www_form_urlencoded_tuple("payment_behavior", "error_if_incomplete");
        then.status(200).json_body(json!({"id": "si_2"}));
    });

    let added = provider(&server)
        .add_deployment(
            &customer(),
            Some(&item().subscription),
            deployment(),
            &price(),
        )
        .await
        .unwrap();

    created.assert();
    assert_eq!(added.subscription.as_str(), "sub_1");
    assert_eq!(added.item.as_str(), "si_2");
}

#[tokio::test]
async fn a_subscription_answer_without_an_item_is_a_provider_failure() {
    let server = MockServer::start();
    price_known(&server);
    server.mock(|when, then| {
        when.method(POST).path("/v1/subscriptions");
        then.status(200)
            .json_body(json!({"id": "sub_9", "items": {"data": []}}));
    });

    let error = provider(&server)
        .add_deployment(&customer(), None, deployment(), &price())
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        CoreError::Billing(BillingError::Provider { .. })
    ));
}

#[tokio::test]
async fn an_incomplete_subscription_is_a_refused_payment() {
    let server = MockServer::start();
    price_known(&server);
    server.mock(|when, then| {
        when.method(POST).path("/v1/subscriptions");
        then.status(200).json_body(json!({
            "id": "sub_9",
            "status": "incomplete",
            "items": {"data": [{"id": "si_9"}]}
        }));
    });

    let error = provider(&server)
        .add_deployment(&customer(), None, deployment(), &price())
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        CoreError::Billing(BillingError::PaymentRefused { .. })
    ));
}

#[tokio::test]
async fn a_card_refusal_is_a_refused_payment_whose_reason_is_generic() {
    for (status, kind) in [(402, "card_error"), (400, "card_error"), (402, "api_error")] {
        let server = MockServer::start();
        price_known(&server);
        server.mock(|when, then| {
            when.method(POST).path("/v1/subscriptions");
            then.status(status)
                .json_body(error_body(kind, "card_declined"));
        });

        let error = provider(&server)
            .add_deployment(&customer(), None, deployment(), &price())
            .await
            .unwrap_err();

        let CoreError::Billing(BillingError::PaymentRefused { reason }) = error else {
            panic!("{status} {kind}: expected a refused payment, got {error:?}");
        };
        assert!(
            !reason.contains("card_declined") && !reason.contains("do not echo"),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn any_other_failure_is_a_provider_failure() {
    for status in [500, 400, 429] {
        let server = MockServer::start();
        price_known(&server);
        server.mock(|when, then| {
            when.method(POST).path("/v1/subscription_items");
            then.status(status)
                .json_body(error_body("api_error", "lock_timeout"));
        });

        let error = provider(&server)
            .add_deployment(
                &customer(),
                Some(&item().subscription),
                deployment(),
                &price(),
            )
            .await
            .unwrap_err();

        assert!(
            matches!(error, CoreError::Billing(BillingError::Provider { .. })),
            "{status}: {error:?}"
        );
    }
}

#[tokio::test]
async fn changing_the_price_updates_the_item_with_a_proration() {
    let server = MockServer::start();
    price_known(&server);
    let updated = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/subscription_items/si_1")
            .header("Idempotency-Key", "sub:si_1:price:price_1")
            .x_www_form_urlencoded_tuple("price_data[product]", "prod_1")
            .x_www_form_urlencoded_tuple("price_data[currency]", "eur")
            .x_www_form_urlencoded_tuple("price_data[unit_amount]", "4900")
            .x_www_form_urlencoded_tuple("price_data[recurring][interval]", "month")
            .x_www_form_urlencoded_tuple("proration_behavior", "create_prorations");
        then.status(200).json_body(json!({"id": "si_1"}));
    });

    provider(&server)
        .change_price(&item(), &price())
        .await
        .unwrap();

    updated.assert();
}

#[tokio::test]
async fn removing_a_deployment_deletes_its_item_with_a_proration() {
    let server = MockServer::start();
    let deleted = server.mock(|when, then| {
        when.method(DELETE)
            .path("/v1/subscription_items/si_1")
            .query_param("proration_behavior", "create_prorations")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Idempotency-Key", "sub:si_1:remove");
        then.status(200)
            .json_body(json!({"id": "si_1", "deleted": true}));
    });

    provider(&server).remove_deployment(&item()).await.unwrap();

    deleted.assert();
}

#[tokio::test]
async fn removing_the_last_item_cancels_the_subscription_instead() {
    let server = MockServer::start();
    let refused = server.mock(|when, then| {
        when.method(DELETE).path("/v1/subscription_items/si_1");
        then.status(400).json_body(error_body(
            "invalid_request_error",
            "subscription_item_deletion_last_item",
        ));
    });
    let cancelled = server.mock(|when, then| {
        when.method(DELETE)
            .path("/v1/subscriptions/sub_1")
            .query_param("prorate", "true");
        then.status(200)
            .json_body(json!({"id": "sub_1", "status": "canceled"}));
    });

    provider(&server).remove_deployment(&item()).await.unwrap();

    refused.assert();
    cancelled.assert();
}

#[tokio::test]
async fn an_item_or_a_subscription_already_gone_is_a_success() {
    let server = MockServer::start();
    let item_gone = server.mock(|when, then| {
        when.method(DELETE).path("/v1/subscription_items/si_1");
        then.status(404)
            .json_body(error_body("invalid_request_error", "resource_missing"));
    });
    provider(&server).remove_deployment(&item()).await.unwrap();
    item_gone.assert();

    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(DELETE).path("/v1/subscription_items/si_1");
        then.status(400).json_body(error_body(
            "invalid_request_error",
            "subscription_item_deletion_last_item",
        ));
    });
    let subscription_gone = server.mock(|when, then| {
        when.method(DELETE).path("/v1/subscriptions/sub_1");
        then.status(404)
            .json_body(error_body("invalid_request_error", "resource_missing"));
    });
    provider(&server).remove_deployment(&item()).await.unwrap();
    subscription_gone.assert();
}

#[tokio::test]
async fn a_failed_removal_is_a_provider_failure() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(DELETE).path("/v1/subscription_items/si_1");
        then.status(500).json_body(error_body("api_error", "boom"));
    });

    let error = provider(&server)
        .remove_deployment(&item())
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        CoreError::Billing(BillingError::Provider { .. })
    ));
}

fn instant(year: i32, month: u32, day: u32) -> i64 {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0)
        .unwrap()
        .timestamp()
}

fn reader() -> autharie_stripe::StripePaymentProvider {
    autharie_stripe::StripePaymentProvider::new(common::config("http://127.0.0.1:1".to_string()))
        .unwrap()
}

fn read(kind: &str, object: Value) -> ProviderEventKind {
    let payload = serde_json::to_vec(&json!({
        "id": "evt_42",
        "type": kind,
        "data": {"object": object}
    }))
    .unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
    let mut mac = Hmac::<Sha256>::new_from_slice(WEBHOOK_SECRET.as_bytes()).unwrap();
    mac.update(format!("{}.", now.timestamp()).as_bytes());
    mac.update(&payload);
    let header = format!(
        "t={},v1={}",
        now.timestamp(),
        hex::encode(mac.finalize().into_bytes())
    );

    reader().read_event(&payload, &header, now).unwrap().kind
}

fn subscription_invoice(extra: Value) -> Value {
    let mut object = json!({
        "id": "in_1",
        "customer": "cus_1",
        "subscription": "sub_1",
        "created": instant(2026, 12, 1),
        "period_start": instant(2026, 11, 15),
        "lines": {"data": [
            {
                "amount": 4900,
                "description": "1 x Pro",
                "period": {"start": instant(2026, 12, 1), "end": instant(2027, 1, 1)},
                "subscription_item": "si_1"
            },
            {
                "amount": 100,
                "description": "no item",
                "period": {"start": instant(2026, 12, 1), "end": instant(2027, 1, 1)},
                "subscription_item": null
            },
            {
                "amount": 200,
                "description": "bad item",
                "period": {"start": instant(2026, 12, 1), "end": instant(2027, 1, 1)},
                "subscription_item": "not an item"
            }
        ]}
    });
    object
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    object
}

#[test]
fn the_four_invoice_events_of_a_subscription_carry_its_lines_and_state() {
    for (kind, state) in [
        ("invoice.finalized", InvoiceState::Open),
        ("invoice.paid", InvoiceState::Paid),
        ("invoice.payment_failed", InvoiceState::PaymentFailed),
        ("invoice.marked_uncollectible", InvoiceState::Uncollectible),
    ] {
        let ProviderEventKind::SubscriptionInvoice {
            customer: read_customer,
            invoice,
            period,
            lines,
            state: read_state,
        } = read(kind, subscription_invoice(json!({})))
        else {
            panic!("{kind}: not a subscription invoice");
        };

        assert_eq!(read_customer, customer());
        assert_eq!(invoice, ProviderInvoiceId::parse("in_1").unwrap());
        assert_eq!(period, BillingPeriod::new(2026, 12).unwrap(), "{kind}");
        assert_eq!(read_state, state);
        assert_eq!(
            lines.len(),
            1,
            "lines without a subscription item are skipped"
        );
        assert_eq!(lines[0].item.as_str(), "si_1");
        assert_eq!(lines[0].amount, Money::from_minor(4900));
        assert_eq!(lines[0].description, "1 x Pro");
        assert_eq!(
            lines[0].period_start,
            Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
        );
        assert_eq!(
            lines[0].period_end,
            Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap()
        );
    }
}

#[test]
fn the_period_is_the_month_the_invoice_was_issued_even_when_a_line_looks_back() {
    let kind = read(
        "invoice.paid",
        subscription_invoice(json!({"lines": {"data": [{
            "amount": -1200,
            "description": "Unused time",
            "subscription_item": "si_1",
            "period": {"start": instant(2026, 11, 20), "end": instant(2026, 12, 1)},
        }]}})),
    );

    let ProviderEventKind::SubscriptionInvoice { period, .. } = kind else {
        panic!("not a subscription invoice");
    };
    assert_eq!(period, BillingPeriod::new(2026, 12).unwrap());
}

#[test]
fn the_period_falls_back_to_the_invoice_start_when_there_are_no_lines() {
    let kind = read(
        "invoice.paid",
        subscription_invoice(json!({"created": null, "lines": {"data": []}})),
    );

    let ProviderEventKind::SubscriptionInvoice { period, lines, .. } = kind else {
        panic!("not a subscription invoice");
    };
    assert_eq!(period, BillingPeriod::new(2026, 11).unwrap());
    assert!(lines.is_empty());
}

#[test]
fn an_invoice_that_names_a_statement_keeps_its_legacy_meaning() {
    let statement = Uuid::from_u128(0x5747);
    let kind = read(
        "invoice.paid",
        subscription_invoice(json!({"metadata": {"statement_id": statement.to_string()}})),
    );

    assert!(matches!(
        kind,
        ProviderEventKind::InvoicePaid {
            statement: Some(_),
            ..
        }
    ));
}

#[test]
fn an_invoice_without_a_subscription_keeps_its_legacy_meaning() {
    for subscription in [Value::Null, json!(null)] {
        let kind = read(
            "invoice.payment_failed",
            subscription_invoice(json!({"subscription": subscription})),
        );

        assert!(matches!(
            kind,
            ProviderEventKind::PaymentFailed {
                statement: None,
                ..
            }
        ));
    }
}

#[test]
fn a_partial_subscription_invoice_is_ignored() {
    for object in [
        json!({"id": "in_1", "subscription": "sub_1"}),
        json!({"subscription": "sub_1", "customer": "cus_1", "period_start": 1}),
        subscription_invoice(json!({"customer": null})),
        subscription_invoice(json!({"lines": "nope", "created": null, "period_start": null})),
    ] {
        assert_eq!(
            read("invoice.finalized", object),
            ProviderEventKind::Ignored
        );
    }
}
