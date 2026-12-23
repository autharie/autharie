mod common;

use autharie_domain::CoreError;
use autharie_domain::billing::ports::PaymentProvider;
use autharie_domain::billing::{
    BillingDetails, BillingError, ProviderCustomerId, ProviderInvoiceId, ProviderPaymentMethodId,
};
use autharie_domain::organisation::OrganisationId;
use autharie_stripe::{DEFAULT_API_BASE, STRIPE_API_VERSION, StripeConfig, StripePaymentProvider};
use common::{
    SECRET_KEY, WEBHOOK_SECRET, config, details, full_details, header, line, provider, statement,
    statement_id,
};
use httpmock::prelude::*;
use secrecy::SecretString;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use uuid::Uuid;

fn customer() -> ProviderCustomerId {
    ProviderCustomerId::parse("cus_123").unwrap()
}

fn search_result(data: Value) -> Value {
    json!({"object": "search_result", "data": data, "has_more": false})
}

fn no_invoice_yet(server: &MockServer) -> httpmock::Mock<'_> {
    found_invoices(server, json!([]))
}

/// An offer with no product in the catalogue: its lines keep a free amount.
fn no_catalogue_product(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(GET).path("/v1/products/search");
        then.status(200).json_body(search_result(json!([])));
    })
}

fn found_invoices(server: &MockServer, data: Value) -> httpmock::Mock<'_> {
    no_catalogue_product(server);
    server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoices/search")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .query_param(
                "query",
                format!("metadata['statement_id']:'{}'", statement_id()),
            );
        then.status(200).json_body(search_result(data));
    })
}

fn reason(error: CoreError) -> String {
    match error {
        CoreError::Billing(BillingError::Provider { reason }) => reason,
        other => panic!("expected a provider failure, got {other:?}"),
    }
}

#[test]
fn the_api_constants_are_the_documented_ones() {
    assert_eq!(STRIPE_API_VERSION, "2024-06-20");
    assert_eq!(DEFAULT_API_BASE, "https://api.stripe.com");
}

#[tokio::test]
async fn creating_a_customer_posts_the_details_under_a_per_organisation_key() {
    let server = MockServer::start();
    let organisation = OrganisationId::from_uuid(Uuid::from_u128(0x0e6));
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Idempotency-Key", format!("customer:{}", organisation.0))
            .x_www_form_urlencoded_tuple("name", "Acme SAS")
            .x_www_form_urlencoded_tuple("email", "billing@acme.test")
            .x_www_form_urlencoded_tuple("address[line1]", "1 rue de la Paix")
            .x_www_form_urlencoded_tuple("address[postal_code]", "75002")
            .x_www_form_urlencoded_tuple("address[city]", "Paris")
            .x_www_form_urlencoded_tuple("address[country]", "FR")
            .x_www_form_urlencoded_tuple("metadata[organisation_id]", organisation.0.to_string())
            .matches(|request| {
                let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or_default())
                    .into_owned();
                !body.contains("line2") && !body.contains("vat_number") && !body.contains("siren")
            });
        then.status(200).json_body(json!({"id": "cus_123"}));
    });

    let created = provider(&server)
        .create_customer(&organisation, &details())
        .await
        .unwrap();

    assert_eq!(created.as_str(), "cus_123");
    mock.assert();
}

#[tokio::test]
async fn the_optional_details_are_sent_only_when_set() {
    let server = MockServer::start();
    let organisation = OrganisationId::from_uuid(Uuid::from_u128(0x0e6));
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers")
            .x_www_form_urlencoded_tuple("address[line2]", "Bat. B")
            .x_www_form_urlencoded_tuple("metadata[vat_number]", "FR12345678901")
            .x_www_form_urlencoded_tuple("metadata[siren]", "123456789");
        then.status(200).json_body(json!({"id": "cus_123"}));
    });

    provider(&server)
        .create_customer(&organisation, &full_details())
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn updating_a_customer_posts_the_details_under_a_key_carrying_a_fresh_uuid() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .x_www_form_urlencoded_tuple("name", "Acme SAS")
            .x_www_form_urlencoded_tuple("address[city]", "Paris")
            .x_www_form_urlencoded_tuple("metadata[vat_number]", "")
            .x_www_form_urlencoded_tuple("metadata[siren]", "")
            .matches(|request| {
                let body = request.body.as_deref().unwrap_or_default();
                header(request, "Idempotency-Key")
                    .and_then(|key| key.strip_prefix("customer:cus_123:update:"))
                    .and_then(|rest| Uuid::parse_str(rest).ok())
                    .is_some_and(|uuid| uuid.get_version_num() == 4)
                    && !String::from_utf8_lossy(body).contains("organisation_id")
            });
        then.status(200).json_body(json!({"id": "cus_123"}));
    });

    provider(&server)
        .update_customer(&customer(), &details())
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn updating_a_customer_sends_the_tax_identifiers_it_holds() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .x_www_form_urlencoded_tuple("metadata[vat_number]", "FR12345678901")
            .x_www_form_urlencoded_tuple("metadata[siren]", "123456789");
        then.status(200).json_body(json!({"id": "cus_123"}));
    });

    provider(&server)
        .update_customer(&customer(), &full_details())
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn updating_a_customer_clears_a_tax_identifier_that_is_gone() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .x_www_form_urlencoded_tuple("metadata[vat_number]", "")
            .x_www_form_urlencoded_tuple("metadata[siren]", "123456789");
        then.status(200).json_body(json!({"id": "cus_123"}));
    });
    let details = BillingDetails {
        vat_number: None,
        ..full_details()
    };

    provider(&server)
        .update_customer(&customer(), &details)
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn updating_a_customer_clears_an_address_line_that_is_gone() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .x_www_form_urlencoded_tuple("address[line2]", "");
        then.status(200).json_body(json!({"id": "cus_123"}));
    });

    provider(&server)
        .update_customer(&customer(), &details())
        .await
        .unwrap();

    mock.assert();
}

static UPDATE_KEYS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

#[tokio::test]
async fn updating_a_customer_twice_with_the_same_details_never_reuses_a_key() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .matches(|request| {
                let key = header(request, "Idempotency-Key").unwrap_or_default();
                UPDATE_KEYS.lock().unwrap().insert(key.to_string());
                true
            });
        then.status(200).json_body(json!({"id": "cus_123"}));
    });
    let provider = provider(&server);

    for _ in 0..2 {
        provider
            .update_customer(&customer(), &details())
            .await
            .unwrap();
    }

    mock.assert_hits(2);
    assert_eq!(UPDATE_KEYS.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_setup_session_is_opened_under_a_fresh_key_each_time() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .x_www_form_urlencoded_tuple("mode", "setup")
            .x_www_form_urlencoded_tuple("customer", "cus_123")
            .x_www_form_urlencoded_tuple("currency", "eur")
            .x_www_form_urlencoded_tuple("success_url", "https://app.test/billing?done=1")
            .x_www_form_urlencoded_tuple("cancel_url", "https://app.test/billing?done=1")
            .matches(|request| {
                header(request, "Idempotency-Key")
                    .and_then(|key| key.strip_prefix("checkout:cus_123:"))
                    .and_then(|rest| Uuid::parse_str(rest).ok())
                    .is_some_and(|uuid| uuid.get_version_num() == 4)
            });
        then.status(200)
            .json_body(json!({"id": "cs_1", "url": "https://checkout.stripe.test/c/pay/cs_1"}));
    });
    let provider = provider(&server);

    let url = provider
        .payment_method_session(&customer(), "https://app.test/billing?done=1")
        .await
        .unwrap();
    provider
        .payment_method_session(&customer(), "https://app.test/billing?done=1")
        .await
        .unwrap();

    assert_eq!(url, "https://checkout.stripe.test/c/pay/cs_1");
    mock.assert_hits(2);
}

static SESSION_KEYS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

#[tokio::test]
async fn two_setup_sessions_never_share_a_key() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/checkout/sessions")
            .matches(|request| {
                let key = header(request, "Idempotency-Key").unwrap_or_default();
                SESSION_KEYS.lock().unwrap().insert(key.to_string());
                true
            });
        then.status(200)
            .json_body(json!({"url": "https://c.test/1"}));
    });
    let provider = provider(&server);

    for _ in 0..2 {
        provider
            .payment_method_session(&customer(), "https://app.test/a")
            .await
            .unwrap();
    }

    mock.assert_hits(2);
    assert_eq!(SESSION_KEYS.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_session_without_a_url_is_a_provider_failure() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/checkout/sessions");
        then.status(200).json_body(json!({"id": "cs_1"}));
    });

    let error = provider(&server)
        .payment_method_session(&customer(), "https://app.test/a")
        .await
        .unwrap_err();

    assert!(reason(error).contains("/v1/checkout/sessions"));
}

#[tokio::test]
async fn a_session_url_that_is_not_https_is_a_provider_failure_that_does_not_echo_it() {
    for url in [
        "http://checkout.stripe.test/c/pay/cs_1",
        "javascript:alert(1)",
        "//checkout.stripe.test/c/pay/cs_1",
        "not a url",
        "",
    ] {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/v1/checkout/sessions");
            then.status(200)
                .json_body(json!({"id": "cs_1", "url": url}));
        });

        let error = provider(&server)
            .payment_method_session(&customer(), "https://app.test/a")
            .await
            .unwrap_err();

        let reason = reason(error);
        assert!(reason.contains("/v1/checkout/sessions"), "{reason}");
        assert!(url.is_empty() || !reason.contains(url), "{reason}");
    }
}

#[tokio::test]
async fn the_default_payment_method_is_set_under_a_key_naming_both_ids() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/customers/cus_123")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header(
                "Idempotency-Key",
                "customer:cus_123:default-payment-method:pm_9",
            )
            .x_www_form_urlencoded_tuple("invoice_settings[default_payment_method]", "pm_9");
        then.status(200).json_body(json!({"id": "cus_123"}));
    });

    provider(&server)
        .set_default_payment_method(
            &customer(),
            &ProviderPaymentMethodId::parse("pm_9").unwrap(),
        )
        .await
        .unwrap();

    mock.assert();
}

fn payment_method_pm_9(server: &MockServer, status: u16, body: Value) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(GET)
            .path("/v1/payment_methods/pm_9")
            .header("Authorization", format!("Bearer {SECRET_KEY}"))
            .header("Stripe-Version", STRIPE_API_VERSION);
        then.status(status).json_body(body);
    })
}

#[tokio::test]
async fn the_card_of_a_payment_method_is_what_the_provider_describes_of_it() {
    let server = MockServer::start();
    let mock = payment_method_pm_9(
        &server,
        200,
        json!({
            "id": "pm_9",
            "object": "payment_method",
            "type": "card",
            "card": {
                "brand": "visa",
                "last4": "4242",
                "exp_month": 4,
                "exp_year": 2027,
                "funding": "credit",
                "country": "US"
            }
        }),
    );

    let card = provider(&server)
        .payment_method_card(&ProviderPaymentMethodId::parse("pm_9").unwrap())
        .await
        .unwrap()
        .expect("a card");

    mock.assert();
    assert_eq!(card.brand(), "visa");
    assert_eq!(card.last4(), "4242");
    assert_eq!(card.exp_month(), 4);
    assert_eq!(card.exp_year(), 2027);
}

#[tokio::test]
async fn a_payment_method_that_is_not_a_card_has_no_card() {
    let server = MockServer::start();
    payment_method_pm_9(
        &server,
        200,
        json!({
            "id": "pm_9",
            "object": "payment_method",
            "type": "sepa_debit",
            "sepa_debit": {"last4": "3000", "country": "FR"}
        }),
    );

    let card = provider(&server)
        .payment_method_card(&ProviderPaymentMethodId::parse("pm_9").unwrap())
        .await
        .unwrap();

    assert_eq!(card, None);
}

#[tokio::test]
async fn a_card_the_provider_describes_with_a_bad_last4_is_a_failure_not_a_card() {
    let server = MockServer::start();
    payment_method_pm_9(
        &server,
        200,
        json!({
            "id": "pm_9",
            "type": "card",
            "card": {"brand": "visa", "last4": "42", "exp_month": 4, "exp_year": 2027}
        }),
    );

    let error = provider(&server)
        .payment_method_card(&ProviderPaymentMethodId::parse("pm_9").unwrap())
        .await
        .unwrap_err();

    let reason = reason(error);
    assert!(
        reason.contains("/v1/payment_methods/{payment_method}"),
        "{reason}"
    );
}

#[tokio::test]
async fn a_payment_method_the_provider_does_not_know_is_a_failure() {
    let server = MockServer::start();
    payment_method_pm_9(
        &server,
        404,
        json!({"error": {"type": "invalid_request_error", "code": "resource_missing"}}),
    );

    let error = provider(&server)
        .payment_method_card(&ProviderPaymentMethodId::parse("pm_9").unwrap())
        .await
        .unwrap_err();

    let reason = reason(error);
    assert!(
        reason.contains("/v1/payment_methods/{payment_method}"),
        "{reason}"
    );
}

#[tokio::test]
async fn an_invoice_is_built_item_by_item_then_finalized_under_stable_keys() {
    let server = MockServer::start();
    let auth = format!("Bearer {SECRET_KEY}");
    let statement = statement(vec![line(0xd1, 0x51, 4900), line(0xd2, 0x52, 1234)]);
    let sid = statement_id();

    let search = no_invoice_yet(&server);
    let invoice = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices")
            .header("Authorization", auth.clone())
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header("Idempotency-Key", format!("statement:{sid}"))
            .x_www_form_urlencoded_tuple("customer", "cus_123")
            .x_www_form_urlencoded_tuple("collection_method", "charge_automatically")
            .x_www_form_urlencoded_tuple("currency", "eur")
            .x_www_form_urlencoded_tuple("auto_advance", "false")
            .x_www_form_urlencoded_tuple("pending_invoice_items_behavior", "exclude")
            .x_www_form_urlencoded_tuple("metadata[statement_id]", sid.to_string())
            .x_www_form_urlencoded_tuple("metadata[period]", "2026-11")
            .x_www_form_urlencoded_tuple("description", "Autharie 2026-11");
        then.status(200).json_body(json!({"id": "in_77"}));
    });
    let first_item = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .header("Authorization", auth.clone())
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header("Idempotency-Key", format!("statement:{sid}:line:0"))
            .x_www_form_urlencoded_tuple("customer", "cus_123")
            .x_www_form_urlencoded_tuple("invoice", "in_77")
            .x_www_form_urlencoded_tuple("currency", "eur")
            .x_www_form_urlencoded_tuple("amount", "4900")
            .x_www_form_urlencoded_tuple(
                "description",
                format!(
                    "pro for deployment {}, 2026-11-01T00:00:00+00:00 to 2026-12-01T00:00:00+00:00",
                    Uuid::from_u128(0xd1)
                ),
            )
            .x_www_form_urlencoded_tuple("period[start]", "1793491200")
            .x_www_form_urlencoded_tuple("period[end]", "1796083200")
            .x_www_form_urlencoded_tuple(
                "metadata[deployment_id]",
                Uuid::from_u128(0xd1).to_string(),
            )
            .x_www_form_urlencoded_tuple(
                "metadata[subscription_id]",
                Uuid::from_u128(0x51).to_string(),
            );
        then.status(200).json_body(json!({"id": "ii_1"}));
    });
    let second_item = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .header("Authorization", auth.clone())
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header("Idempotency-Key", format!("statement:{sid}:line:1"))
            .x_www_form_urlencoded_tuple("invoice", "in_77")
            .x_www_form_urlencoded_tuple("amount", "1234")
            .x_www_form_urlencoded_tuple(
                "metadata[deployment_id]",
                Uuid::from_u128(0xd2).to_string(),
            )
            .x_www_form_urlencoded_tuple(
                "metadata[subscription_id]",
                Uuid::from_u128(0x52).to_string(),
            );
        then.status(200).json_body(json!({"id": "ii_2"}));
    });
    let finalize = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/in_77/finalize")
            .header("Authorization", auth.clone())
            .header("Stripe-Version", STRIPE_API_VERSION)
            .header("Idempotency-Key", format!("statement:{sid}:finalize"))
            .x_www_form_urlencoded_tuple("auto_advance", "true");
        then.status(200).json_body(json!({
            "id": "in_77",
            "hosted_invoice_url": "https://invoice.stripe.test/i/in_77"
        }));
    });

    let issued = provider(&server)
        .issue_invoice(&customer(), &statement)
        .await
        .unwrap();

    assert_eq!(issued.id, ProviderInvoiceId::parse("in_77").unwrap());
    assert_eq!(issued.hosted_url, "https://invoice.stripe.test/i/in_77");
    search.assert();
    invoice.assert();
    first_item.assert();
    second_item.assert();
    finalize.assert();
}

#[tokio::test]
async fn a_refused_invoice_item_stops_the_invoice_before_it_is_finalized() {
    let server = MockServer::start();
    no_invoice_yet(&server);
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).json_body(json!({"id": "in_77"}));
    });
    let first_item = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .x_www_form_urlencoded_tuple("amount", "4900");
        then.status(200).json_body(json!({"id": "ii_1"}));
    });
    let refused_item = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .x_www_form_urlencoded_tuple("amount", "1234");
        then.status(400).json_body(json!({
            "error": {
                "type": "invalid_request_error",
                "code": "amount_too_large",
                "message": "customer cus_123 cannot be charged"
            }
        }));
    });
    let finalize = server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_77/finalize");
        then.status(200).json_body(json!({
            "id": "in_77",
            "hosted_invoice_url": "https://invoice.stripe.test/i/in_77"
        }));
    });
    let statement = statement(vec![line(0xd1, 0x51, 4900), line(0xd2, 0x52, 1234)]);

    let error = provider(&server)
        .issue_invoice(&customer(), &statement)
        .await
        .unwrap_err();

    let reason = reason(error);
    assert!(reason.contains("400"), "{reason}");
    assert!(reason.contains("/v1/invoiceitems"), "{reason}");
    assert!(reason.contains("invalid_request_error"), "{reason}");
    assert!(reason.contains("amount_too_large"), "{reason}");
    assert!(!reason.contains("cus_123"), "{reason}");
    assert!(!reason.contains("cannot be charged"), "{reason}");
    first_item.assert();
    refused_item.assert();
    finalize.assert_hits(0);
}

#[tokio::test]
async fn a_finalized_invoice_without_a_hosted_url_is_a_provider_failure() {
    let server = MockServer::start();
    no_invoice_yet(&server);
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).json_body(json!({"id": "in_77"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoiceitems");
        then.status(200).json_body(json!({"id": "ii_1"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_77/finalize");
        then.status(200)
            .json_body(json!({"id": "in_77", "hosted_invoice_url": null}));
    });

    let error = provider(&server)
        .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
        .await
        .unwrap_err();

    assert!(reason(error).contains("/v1/invoices/{invoice}/finalize"));
}

#[tokio::test]
async fn a_finalized_invoice_whose_hosted_url_is_not_https_is_a_provider_failure() {
    for url in [
        "http://invoice.stripe.test/i/in_77",
        "javascript:alert(1)",
        "nope",
    ] {
        let server = MockServer::start();
        no_invoice_yet(&server);
        server.mock(|when, then| {
            when.method(POST).path("/v1/invoices");
            then.status(200).json_body(json!({"id": "in_77"}));
        });
        server.mock(|when, then| {
            when.method(POST).path("/v1/invoiceitems");
            then.status(200).json_body(json!({"id": "ii_1"}));
        });
        server.mock(|when, then| {
            when.method(POST).path("/v1/invoices/in_77/finalize");
            then.status(200)
                .json_body(json!({"id": "in_77", "hosted_invoice_url": url}));
        });

        let error = provider(&server)
            .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
            .await
            .unwrap_err();

        let reason = reason(error);
        assert!(
            reason.contains("/v1/invoices/{invoice}/finalize"),
            "{reason}"
        );
        assert!(!reason.contains(url), "{reason}");
    }
}

#[tokio::test]
async fn the_invoice_of_a_statement_is_looked_up_by_its_metadata_before_one_is_created() {
    let server = MockServer::start();
    let search = no_invoice_yet(&server);
    let invoice = server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).json_body(json!({"id": "in_77"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoiceitems");
        then.status(200).json_body(json!({"id": "ii_1"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_77/finalize");
        then.status(200).json_body(json!({
            "id": "in_77",
            "hosted_invoice_url": "https://invoice.stripe.test/i/in_77"
        }));
    });

    provider(&server)
        .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
        .await
        .unwrap();

    search.assert_hits(1);
    invoice.assert_hits(1);
}

#[tokio::test]
async fn the_lookup_query_travels_url_encoded() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let served = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut chunk = [0_u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut chunk).unwrap();
            request.extend_from_slice(&chunk[..read]);
        }
        let body = search_result(json!([{
            "id": "in_9",
            "status": "paid",
            "subtotal": 4900,
            "hosted_invoice_url": "https://invoice.stripe.test/i/in_9"
        }]))
        .to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();

        String::from_utf8_lossy(&request)
            .lines()
            .next()
            .unwrap()
            .to_string()
    });
    let provider = StripePaymentProvider::new(config(base)).unwrap();

    provider
        .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
        .await
        .unwrap();

    let request_line = served.join().unwrap();
    assert_eq!(
        request_line,
        format!(
            "GET /v1/invoices/search?query=metadata%5B%27statement_id%27%5D%3A%27{}%27 HTTP/1.1",
            statement_id()
        )
    );
}

fn draft_found(server: &MockServer) {
    found_invoices(
        server,
        json!([{"id": "in_88", "status": "draft", "hosted_invoice_url": null}]),
    );
}

fn draft_items<'a>(server: &'a MockServer, items: Value) -> httpmock::Mock<'a> {
    server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoiceitems")
            .query_param("invoice", "in_88");
        then.status(200)
            .json_body(json!({"object": "list", "data": items, "has_more": false}));
    })
}

fn draft_subtotal(server: &MockServer, subtotal: i64) {
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/in_88");
        then.status(200)
            .json_body(json!({"id": "in_88", "status": "draft", "subtotal": subtotal}));
    });
}

fn item_of<'a>(server: &'a MockServer, line: usize, amount: &str) -> httpmock::Mock<'a> {
    let key = format!("statement:{}:line:{line}", statement_id());
    server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .header("Idempotency-Key", key)
            .x_www_form_urlencoded_tuple("invoice", "in_88")
            .x_www_form_urlencoded_tuple("metadata[line]", line.to_string())
            .x_www_form_urlencoded_tuple("amount", amount);
        then.status(200).json_body(json!({"id": "ii_9"}));
    })
}

fn finalized_draft(server: &MockServer) -> httpmock::Mock<'_> {
    let key = format!("statement:{}:finalize", statement_id());
    server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoices/in_88/finalize")
            .header("Idempotency-Key", key);
        then.status(200).json_body(json!({
            "id": "in_88",
            "hosted_invoice_url": "https://invoice.stripe.test/i/in_88"
        }));
    })
}

#[tokio::test]
async fn a_draft_invoice_found_gets_only_the_missing_items_then_is_finalized() {
    let server = MockServer::start();
    draft_found(&server);
    let present = draft_items(&server, json!([{"id": "ii_1", "metadata": {"line": "0"}}]));
    draft_subtotal(&server, 6134);
    let created = server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).json_body(json!({"id": "in_other"}));
    });
    let first_item = item_of(&server, 0, "4900");
    let second_item = item_of(&server, 1, "1234");
    let finalize = finalized_draft(&server);

    let issued = provider(&server)
        .issue_invoice(
            &customer(),
            &statement(vec![line(0xd1, 0x51, 4900), line(0xd2, 0x52, 1234)]),
        )
        .await
        .unwrap();

    assert_eq!(issued.id, ProviderInvoiceId::parse("in_88").unwrap());
    assert_eq!(issued.hosted_url, "https://invoice.stripe.test/i/in_88");
    present.assert();
    created.assert_hits(0);
    first_item.assert_hits(0);
    second_item.assert();
    finalize.assert();
}

#[tokio::test]
async fn the_items_of_a_draft_are_read_to_the_last_page() {
    let server = MockServer::start();
    draft_found(&server);
    server.mock(|when, then| {
        when.method(GET)
            .path("/v1/invoiceitems")
            .query_param("starting_after", "ii_1");
        then.status(200).json_body(
            json!({"data": [{"id": "ii_2", "metadata": {"line": "1"}}], "has_more": false}),
        );
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoiceitems");
        then.status(200).json_body(
            json!({"data": [{"id": "ii_1", "metadata": {"line": "0"}}], "has_more": true}),
        );
    });
    draft_subtotal(&server, 6134);
    let added = server.mock(|when, then| {
        when.method(POST).path("/v1/invoiceitems");
        then.status(200).json_body(json!({"id": "ii_9"}));
    });
    let finalize = finalized_draft(&server);

    provider(&server)
        .issue_invoice(
            &customer(),
            &statement(vec![line(0xd1, 0x51, 4900), line(0xd2, 0x52, 1234)]),
        )
        .await
        .unwrap();

    added.assert_hits(0);
    finalize.assert();
}

#[tokio::test]
async fn a_draft_with_another_amount_is_not_finalized() {
    let server = MockServer::start();
    draft_found(&server);
    draft_items(&server, json!([{"id": "ii_1", "metadata": {}}]));
    draft_subtotal(&server, 9800);
    item_of(&server, 0, "4900");
    let finalize = finalized_draft(&server);

    let error = provider(&server)
        .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
        .await
        .unwrap_err();

    assert_eq!(mismatch(error), ("in_88".to_string(), 4900, Some(9800)));
    finalize.assert_hits(0);
}

fn mismatch(error: CoreError) -> (String, i64, Option<i64>) {
    match error {
        CoreError::Billing(BillingError::InvoiceMismatch {
            invoice,
            expected,
            found,
        }) => (invoice, expected, found),
        other => panic!("expected a mismatch, got {other:?}"),
    }
}

#[tokio::test]
async fn an_invoice_already_sent_with_another_amount_is_refused() {
    for status in ["open", "paid", "uncollectible"] {
        for subtotal in [json!(0), json!(1234), json!(null)] {
            let server = MockServer::start();
            found_invoices(
                &server,
                json!([{
                    "id": "in_99",
                    "status": status,
                    "subtotal": subtotal,
                    "hosted_invoice_url": "https://invoice.stripe.test/i/in_99"
                }]),
            );

            let error = provider(&server)
                .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
                .await
                .unwrap_err();

            assert_eq!(
                mismatch(error),
                ("in_99".to_string(), 4900, subtotal.as_i64()),
                "{status}"
            );
        }
    }
}

#[tokio::test]
async fn an_invoice_already_open_paid_or_uncollectible_is_returned_without_creating_anything() {
    for status in ["open", "paid", "uncollectible"] {
        let server = MockServer::start();
        let search = found_invoices(
            &server,
            json!([{
                "id": "in_99",
                "status": status,
                "subtotal": 4900,
                "hosted_invoice_url": "https://invoice.stripe.test/i/in_99"
            }]),
        );
        let anything = server.mock(|when, then| {
            when.method(POST);
            then.status(200).json_body(json!({"id": "in_other"}));
        });

        let issued = provider(&server)
            .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
            .await
            .unwrap();

        assert_eq!(
            issued.id,
            ProviderInvoiceId::parse("in_99").unwrap(),
            "{status}"
        );
        assert_eq!(
            issued.hosted_url, "https://invoice.stripe.test/i/in_99",
            "{status}"
        );
        search.assert();
        anything.assert_hits(0);
    }
}

#[tokio::test]
async fn an_invoice_found_without_a_usable_hosted_url_is_a_provider_failure() {
    for hosted in [
        json!(null),
        json!("http://invoice.stripe.test/i/in_99"),
        json!("nope"),
    ] {
        let server = MockServer::start();
        found_invoices(
            &server,
            json!([{"id": "in_99", "status": "open", "subtotal": 4900, "hosted_invoice_url": hosted}]),
        );
        let anything = server.mock(|when, then| {
            when.method(POST);
            then.status(200).json_body(json!({"id": "in_other"}));
        });

        let error = provider(&server)
            .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
            .await
            .unwrap_err();

        let reason = reason(error);
        assert!(reason.contains("/v1/invoices/search"), "{reason}");
        assert!(!reason.contains("in_99/"), "{reason}");
        anything.assert_hits(0);
    }
}

#[tokio::test]
async fn an_invoice_in_any_other_state_is_a_provider_failure_and_nothing_is_created() {
    for status in [json!("void"), json!("deleted"), json!(null)] {
        let server = MockServer::start();
        found_invoices(
            &server,
            json!([{
                "id": "in_99",
                "status": status,
                "hosted_invoice_url": "https://invoice.stripe.test/i/in_99"
            }]),
        );
        let anything = server.mock(|when, then| {
            when.method(POST);
            then.status(200).json_body(json!({"id": "in_other"}));
        });

        let error = provider(&server)
            .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
            .await
            .unwrap_err();

        let reason = reason(error);
        assert!(reason.contains("/v1/invoices/search"), "{reason}");
        anything.assert_hits(0);
    }
}

#[tokio::test]
async fn a_lookup_stripe_refuses_creates_nothing() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/search");
        then.status(429)
            .json_body(json!({"error": {"type": "invalid_request_error", "code": "rate_limit"}}));
    });
    let anything = server.mock(|when, then| {
        when.method(POST);
        then.status(200).json_body(json!({"id": "in_other"}));
    });

    let error = provider(&server)
        .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
        .await
        .unwrap_err();

    let reason = reason(error);
    assert!(reason.starts_with("GET /v1/invoices/search"), "{reason}");
    assert!(reason.contains("429"), "{reason}");
    assert!(!reason.contains(SECRET_KEY), "{reason}");
    anything.assert_hits(0);
}

#[tokio::test]
async fn a_refused_lookup_never_carries_the_key_nor_the_statement() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/search");
        then.status(401).json_body(json!({
            "error": {"type": "invalid_request_error", "message": format!("Invalid API Key {SECRET_KEY}")}
        }));
    });

    let error = provider(&server)
        .issue_invoice(&customer(), &statement(vec![line(0xd1, 0x51, 4900)]))
        .await
        .unwrap_err();

    let rendered = format!("{error} {error:?}");
    assert!(!rendered.contains(SECRET_KEY), "{rendered}");
    assert!(
        !rendered.contains(&statement_id().to_string()),
        "{rendered}"
    );
}

#[tokio::test]
async fn a_customer_id_cannot_climb_out_of_its_path() {
    let server = MockServer::start();
    let reached = server.mock(|when, then| {
        when.method(POST).path("/v1/customers/cus_123");
        then.status(200).json_body(json!({"id": "cus_123"}));
    });
    let hostile = ProviderCustomerId::parse("cus_123/../../checkout/sessions?x=1#y").unwrap();

    let outcome = provider(&server)
        .update_customer(&hostile, &details())
        .await;

    assert!(outcome.is_err());
    reached.assert_hits(0);
}

#[tokio::test]
async fn a_rejected_key_never_reaches_the_error() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(401).json_body(json!({
            "error": {
                "type": "invalid_request_error",
                "message": format!("Invalid API Key provided: {SECRET_KEY}")
            }
        }));
    });

    let error = provider(&server)
        .create_customer(&OrganisationId::new(), &details())
        .await
        .unwrap_err();

    let rendered = format!("{error} {error:?}");
    assert!(!rendered.contains(SECRET_KEY), "{rendered}");
    assert!(!rendered.contains("sk_test"), "{rendered}");
    assert!(rendered.contains("401"), "{rendered}");
    assert!(rendered.contains("/v1/customers"), "{rendered}");
    assert!(rendered.contains("invalid_request_error"), "{rendered}");
}

#[tokio::test]
async fn an_error_body_that_is_not_json_still_gives_a_status() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(502).body(format!("<html>{SECRET_KEY}</html>"));
    });

    let error = provider(&server)
        .create_customer(&OrganisationId::new(), &details())
        .await
        .unwrap_err();

    let rendered = reason(error);
    assert!(rendered.contains("502"), "{rendered}");
    assert!(!rendered.contains(SECRET_KEY), "{rendered}");
}

#[tokio::test]
async fn an_error_type_that_is_not_a_token_is_left_out() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(400).json_body(json!({
            "error": {"type": format!("see {SECRET_KEY}"), "code": "card_declined"}
        }));
    });

    let error = provider(&server)
        .create_customer(&OrganisationId::new(), &details())
        .await
        .unwrap_err();

    let rendered = reason(error);
    assert!(!rendered.contains(SECRET_KEY), "{rendered}");
    assert!(rendered.contains("card_declined"), "{rendered}");
}

#[tokio::test]
async fn an_unreachable_endpoint_is_a_provider_failure_without_the_key() {
    let provider = StripePaymentProvider::new(config("http://127.0.0.1:1".to_string())).unwrap();

    let error = provider
        .create_customer(&OrganisationId::new(), &details())
        .await
        .unwrap_err();

    let rendered = format!("{error} {error:?}");
    assert!(matches!(
        error,
        CoreError::Billing(BillingError::Provider { .. })
    ));
    assert!(!rendered.contains(SECRET_KEY), "{rendered}");
    assert!(!rendered.contains("127.0.0.1"), "{rendered}");
}

#[tokio::test]
async fn a_trailing_slash_on_the_base_is_ignored() {
    let server = MockServer::start();
    let mock = server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).json_body(json!({"id": "cus_123"}));
    });
    let provider = StripePaymentProvider::new(config(format!("{}/", server.base_url()))).unwrap();

    provider
        .create_customer(&OrganisationId::new(), &details())
        .await
        .unwrap();

    mock.assert();
}

#[tokio::test]
async fn an_answer_that_is_not_the_expected_shape_is_a_provider_failure() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(POST).path("/v1/customers");
        then.status(200).body("not json");
    });

    let error = provider(&server)
        .create_customer(&OrganisationId::new(), &details())
        .await
        .unwrap_err();

    assert!(reason(error).contains("/v1/customers"));
}

#[test]
fn an_api_base_that_is_not_https_is_refused_unless_it_is_a_loopback_address() {
    for base in [
        "http://api.stripe.com",
        "http://stripe.test",
        "http://127.0.0.1.evil.test",
        "http://localhost.evil.test",
        "http://0.0.0.0:8080",
        "http://10.0.0.1",
        "ftp://127.0.0.1",
        "ws://localhost",
    ] {
        assert_eq!(
            StripePaymentProvider::new(config(base.to_string())).unwrap_err(),
            BillingError::NotConfigured,
            "{base}"
        );
    }
}

#[test]
fn an_https_api_base_and_a_loopback_one_are_accepted() {
    for base in [
        "https://api.stripe.com",
        "https://proxy.test/stripe/",
        "http://127.0.0.1",
        "http://127.0.0.1:8080",
        "http://localhost:8080",
        "http://LOCALHOST:8080/",
        "http://[::1]:8080",
    ] {
        assert!(
            StripePaymentProvider::new(config(base.to_string())).is_ok(),
            "{base}"
        );
    }
}

#[test]
fn an_empty_or_blank_secret_key_means_billing_is_not_configured() {
    for blank in ["", " ", "\t\n  "] {
        let config = StripeConfig {
            secret_key: SecretString::from(blank),
            ..config("https://api.stripe.test".to_string())
        };

        assert_eq!(
            StripePaymentProvider::new(config).unwrap_err(),
            BillingError::NotConfigured,
            "{blank:?}"
        );
    }
}

#[test]
fn an_empty_or_blank_webhook_secret_means_billing_is_not_configured() {
    for blank in ["", " ", "\t\n  "] {
        let config = StripeConfig {
            webhook_secret: SecretString::from(blank),
            ..config("https://api.stripe.test".to_string())
        };

        assert_eq!(
            StripePaymentProvider::new(config).unwrap_err(),
            BillingError::NotConfigured,
            "{blank:?}"
        );
    }
}

#[test]
fn the_debug_of_the_config_and_of_the_provider_hides_both_secrets() {
    let config = StripeConfig {
        secret_key: SecretString::from(SECRET_KEY),
        webhook_secret: SecretString::from(WEBHOOK_SECRET),
        api_base: "https://api.stripe.test".to_string(),
    };

    let shown = format!("{config:?}");
    assert!(!shown.contains(SECRET_KEY), "{shown}");
    assert!(!shown.contains(WEBHOOK_SECRET), "{shown}");
    assert!(shown.contains("https://api.stripe.test"), "{shown}");
    assert!(shown.contains("[redacted]"), "{shown}");

    let provider = StripePaymentProvider::new(config).unwrap();
    let shown = format!("{provider:?}");
    assert!(!shown.contains(SECRET_KEY), "{shown}");
    assert!(!shown.contains(WEBHOOK_SECRET), "{shown}");
    assert!(!shown.contains("sk_test"), "{shown}");
}

#[tokio::test]
async fn a_line_of_an_offer_in_the_catalogue_points_at_its_product() {
    let server = MockServer::start();
    let statement = statement(vec![line(0xd1, 0x51, 4900)]);
    let sid = statement_id();

    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/search");
        then.status(200).json_body(search_result(json!([])));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).json_body(json!({"id": "in_77"}));
    });
    let product = server.mock(|when, then| {
        when.method(GET)
            .path("/v1/products/search")
            .query_param("query", "metadata['offer_code']:'pro' AND active:'true'");
        then.status(200)
            .json_body(search_result(json!([{"id": "prod_9"}])));
    });
    let item = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .header("Idempotency-Key", format!("statement:{sid}:line:0"))
            .x_www_form_urlencoded_tuple("invoice", "in_77")
            .x_www_form_urlencoded_tuple("price_data[product]", "prod_9")
            .x_www_form_urlencoded_tuple("price_data[currency]", "eur")
            .x_www_form_urlencoded_tuple("price_data[unit_amount]", "4900")
            .x_www_form_urlencoded_tuple("quantity", "1");
        then.status(200).json_body(json!({"id": "ii_1"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_77/finalize");
        then.status(200).json_body(json!({
            "id": "in_77",
            "hosted_invoice_url": "https://invoice.stripe.test/i/in_77"
        }));
    });

    provider(&server)
        .issue_invoice(&customer(), &statement)
        .await
        .unwrap();

    product.assert();
    item.assert();
}

/// @offer-pricing-A6
#[tokio::test]
async fn a_line_says_the_time_it_covers_in_the_unit_of_its_offer() {
    let server = MockServer::start();
    let statement = statement(vec![line(0xd1, 0x51, 4900)]);

    server.mock(|when, then| {
        when.method(GET).path("/v1/invoices/search");
        then.status(200).json_body(search_result(json!([])));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices");
        then.status(200).json_body(json!({"id": "in_77"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v1/products/search");
        then.status(200).json_body(search_result(
            json!([{"id": "prod_9", "metadata": {"unit": "per_deployment_hour"}}]),
        ));
    });
    let item = server.mock(|when, then| {
        when.method(POST)
            .path("/v1/invoiceitems")
            .matches(|request| {
                let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or_default())
                    .into_owned();
                body.contains("hours") && body.contains("price_data%5Btax_behavior%5D=inclusive")
            });
        then.status(200).json_body(json!({"id": "ii_1"}));
    });
    server.mock(|when, then| {
        when.method(POST).path("/v1/invoices/in_77/finalize");
        then.status(200).json_body(json!({
            "id": "in_77",
            "hosted_invoice_url": "https://invoice.stripe.test/i/in_77"
        }));
    });

    provider(&server)
        .issue_invoice(&customer(), &statement)
        .await
        .unwrap();

    item.assert();
}
