use std::collections::BTreeSet;

use autharie_domain::{
    CoreError,
    billing::{
        BillingAccount, BillingAddress, BillingAddressInput, BillingDetails, BillingEmail,
        BillingName, BillingPeriod, ItemRef, Money, PaymentMethodStatus, ProviderCustomerId,
        ProviderSubscriptionId, ProviderSubscriptionItemId, Subscription, SubscriptionTerms,
        TierCode,
        ports::{BillingAccountRepository, SubscriptionRepository},
    },
    deployments::DeploymentId,
    offers::Offer,
    organisation::{OrganisationId, features::IamFeature},
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::billing::{
    PostgresBillingAccountRepository, PostgresSubscriptionRepository,
};
use chrono::{DateTime, TimeZone, Utc};
use uuid::Uuid;

mod support;
use support::pool;

macro_rules! pool_or_skip {
    () => {
        match pool().await {
            Some(pool) => pool,
            None => {
                eprintln!("skipped: DATABASE_URL is not set");
                return;
            }
        }
    };
}

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

async fn scratch<T>(work: impl AsyncFnOnce(SharedTx<'_>) -> Result<T, CoreError>) -> Option<T> {
    let pool = pool().await?;

    Some(
        in_scratch_tx(&pool, map_err, work)
            .await
            .expect("the scratch transaction ran"),
    )
}

fn at(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, 0, 0, 0).unwrap()
}

fn terms() -> SubscriptionTerms {
    SubscriptionTerms {
        tier: TierCode::legacy(Offer::Standard),
        monthly_price: Money::from_minor(4900),
        offer: Offer::Standard,
        features: BTreeSet::from([IamFeature::Mfa]),
        provider_price: None,
    }
}

fn item() -> ItemRef {
    ItemRef {
        subscription: ProviderSubscriptionId::parse("sub_1").unwrap(),
        item: ProviderSubscriptionItemId::parse("si_1").unwrap(),
    }
}

fn details() -> BillingDetails {
    BillingDetails {
        name: BillingName::parse("Acme SAS").unwrap(),
        email: BillingEmail::parse("billing@acme.test").unwrap(),
        address: BillingAddress::parse(BillingAddressInput {
            line1: "1 rue de la Paix",
            line2: None,
            postal_code: "75002",
            city: "Paris",
            country: "fr",
        })
        .unwrap(),
        vat_number: None,
        siren: None,
    }
}

/// @provider-billing-A1
#[tokio::test]
async fn the_provider_item_of_a_subscription_is_read_back_and_survives_closing() {
    let _pool = pool_or_skip!();

    let (open, closed) = scratch(async |tx| {
        let subscriptions = PostgresSubscriptionRepository::new(&tx);
        let deployment = DeploymentId(Uuid::new_v4());
        let subscription =
            Subscription::open(OrganisationId(Uuid::new_v4()), deployment, terms(), at(1))
                .with_provider_item(Some(item()));
        subscriptions.open(&subscription).await?;
        let open = subscriptions.latest_for(&deployment).await?;

        subscriptions
            .close(&subscription.clone().close(at(5))?)
            .await?;
        let closed = subscriptions.latest_for(&deployment).await?;

        Ok((open, closed))
    })
    .await
    .expect("the database is set");

    assert_eq!(
        open.as_ref().and_then(Subscription::provider_item),
        Some(&item())
    );
    assert_eq!(
        closed.as_ref().and_then(Subscription::provider_item),
        Some(&item())
    );
}

/// @provider-billing-A1
#[tokio::test]
async fn the_provider_subscription_of_an_account_is_saved_replaced_and_read_back() {
    let _pool = pool_or_skip!();

    let (first, second) = scratch(async |tx| {
        let accounts = PostgresBillingAccountRepository::new(&tx);
        let account = BillingAccount {
            customer: Some(ProviderCustomerId::parse("cus_1").unwrap()),
            payment_method: PaymentMethodStatus::Valid,
            provider_subscription: Some(ProviderSubscriptionId::parse("sub_1").unwrap()),
            ..BillingAccount::new(OrganisationId(Uuid::new_v4()), details())
        };
        accounts.save(&account).await?;
        let first = accounts.find(&account.organisation_id).await?;

        let cleared = BillingAccount {
            provider_subscription: None,
            ..account.clone()
        };
        accounts.save(&cleared).await?;
        let second = accounts.find(&account.organisation_id).await?;

        Ok((first.zip(Some(account)), second.zip(Some(cleared))))
    })
    .await
    .expect("the database is set");

    let (found, saved) = first.expect("saved");
    assert_eq!(found, saved);
    let (found, saved) = second.expect("saved");
    assert_eq!(found, saved);
    assert_eq!(found.provider_subscription, None);
}

/// @provider-billing-A13
#[tokio::test]
async fn rows_written_before_the_migration_read_back_without_provider_references() {
    let _pool = pool_or_skip!();

    let (subscription, account) = scratch(async |tx| {
        let organisation = Uuid::new_v4();
        let deployment = Uuid::new_v4();

        {
            let mut conn = tx.lock().await;
            sqlx::query(
                "INSERT INTO billing_subscriptions \
                 (id, organisation_id, deployment_id, tier_code, monthly_price_minor, offer, \
                  features, starts_at) \
                 VALUES ($1, $2, $3, 'legacy-standard', 4900, 'standard', '{}', $4)",
            )
            .bind(Uuid::new_v4())
            .bind(organisation)
            .bind(deployment)
            .bind(at(1))
            .execute(&mut ***conn)
            .await
            .map_err(map_err)?;

            sqlx::query(
                "INSERT INTO billing_accounts \
                 (organisation_id, name, email, address_line1, postal_code, city, country, \
                  payment_method) \
                 VALUES ($1, 'Acme SAS', 'billing@acme.test', '1 rue de la Paix', '75002', \
                         'Paris', 'FR', 'missing')",
            )
            .bind(organisation)
            .execute(&mut ***conn)
            .await
            .map_err(map_err)?;
        }

        Ok((
            PostgresSubscriptionRepository::new(&tx)
                .latest_for(&DeploymentId(deployment))
                .await?,
            PostgresBillingAccountRepository::new(&tx)
                .find(&OrganisationId(organisation))
                .await?,
        ))
    })
    .await
    .expect("the database is set");

    assert_eq!(subscription.expect("a row").provider_item(), None);
    assert_eq!(account.expect("a row").provider_subscription, None);
}

/// @provider-billing-A1
#[tokio::test]
async fn a_row_holding_an_item_without_its_subscription_is_refused() {
    let _pool = pool_or_skip!();

    let outcome = scratch(async |tx| {
        let mut conn = tx.lock().await;
        Ok(sqlx::query(
            "INSERT INTO billing_subscriptions \
             (id, organisation_id, deployment_id, tier_code, monthly_price_minor, offer, \
              features, starts_at, provider_item_id) \
             VALUES ($1, $2, $3, 'legacy-standard', 4900, 'standard', '{}', $4, 'si_1')",
        )
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .bind(at(1))
        .execute(&mut ***conn)
        .await
        .is_err())
    })
    .await
    .expect("the database is set");

    assert!(outcome);
}

/// @provider-billing-A11
#[tokio::test]
async fn provider_managed_rows_are_left_out_of_what_closing_rates() {
    let _pool = pool_or_skip!();
    let period = BillingPeriod::new(2026, 12).unwrap();

    let (rated, billable_with_both, billable_provider_only, open_billable) = scratch(async |tx| {
        let subscriptions = PostgresSubscriptionRepository::new(&tx);
        let both = OrganisationId(Uuid::new_v4());
        let provider_only = OrganisationId(Uuid::new_v4());
        let legacy = Subscription::open(both, DeploymentId(Uuid::new_v4()), terms(), at(1));
        let managed = Subscription::open(both, DeploymentId(Uuid::new_v4()), terms(), at(1))
            .with_provider_item(Some(item()));
        let managed_alone =
            Subscription::open(provider_only, DeploymentId(Uuid::new_v4()), terms(), at(1))
                .with_provider_item(Some(item()));
        for subscription in [&legacy, &managed, &managed_alone] {
            subscriptions.open(subscription).await?;
        }

        let billable = subscriptions.organisations_billable_in(period).await?;

        Ok((
            subscriptions.list_in_period(&both, period).await?,
            billable.contains(&both),
            billable.contains(&provider_only),
            subscriptions.list_open_billable(&both).await?.len(),
        ))
    })
    .await
    .expect("the database is set");

    assert_eq!(rated.len(), 1);
    assert_eq!(rated[0].provider_item(), None);
    assert!(billable_with_both);
    assert!(!billable_provider_only);
    assert_eq!(open_billable, 2);
}
