use std::sync::atomic::{AtomicBool, Ordering};

use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    audit::fleet::{FleetActor, FleetAuditAction, FleetTarget, ports::FleetAuditRepository},
    billing::{
        BillingError, BillingUnit, CatalogueOffer, CatalogueRefs, Money, OfferVisibility,
        PaymentCatalogue, ProviderPriceId, ProviderProductId, TierCode, TierLimits,
        offers_admin::{NewOffer, OfferAdminService, OfferAdminServiceImpl, OfferChanges},
        ports::TierRepository,
    },
    deployments::DeploymentId,
    offers::Offer,
    platform::{PlatformRight, PlatformRights, ports::PlatformPolicy},
    quotas::ports::QuotaRepository,
};
use autharie_persistence::{SharedTx, in_scratch_tx, with_tx};
use autharie_postgres::{
    audit::PostgresFleetAuditRepository, billing::PostgresTierRepository,
    quotas::PostgresQuotaRepository,
};
use uuid::Uuid;

mod support;
use support::pool;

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

struct Operator;

impl PlatformPolicy for Operator {
    async fn require(&self, _identity: Identity, _right: PlatformRight) -> Result<(), CoreError> {
        Ok(())
    }

    async fn rights_of(&self, _identity: Identity) -> Result<PlatformRights, CoreError> {
        Ok(PlatformRights::of([]))
    }
}

struct Catalogue {
    failing: AtomicBool,
}

impl Catalogue {
    fn working() -> Self {
        Self {
            failing: AtomicBool::new(false),
        }
    }

    fn failing() -> Self {
        Self {
            failing: AtomicBool::new(true),
        }
    }

    fn outcome(&self) -> Result<(), CoreError> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(CoreError::Billing(BillingError::Provider {
                reason: "down".to_string(),
            }));
        }

        Ok(())
    }
}

impl PaymentCatalogue for Catalogue {
    async fn create_offer(&self, _offer: &CatalogueOffer) -> Result<CatalogueRefs, CoreError> {
        self.outcome()?;
        Ok(CatalogueRefs {
            product: ProviderProductId::new("prod_1"),
            price: ProviderPriceId::new("price_1"),
        })
    }

    async fn update_details(
        &self,
        _refs: &CatalogueRefs,
        _name: &str,
        _description: Option<&str>,
    ) -> Result<(), CoreError> {
        self.outcome()
    }

    async fn replace_price(
        &self,
        _refs: &CatalogueRefs,
        _offer: &CatalogueOffer,
    ) -> Result<ProviderPriceId, CoreError> {
        self.outcome()?;
        Ok(ProviderPriceId::new("price_2"))
    }

    async fn archive_offer(&self, _refs: &CatalogueRefs) -> Result<(), CoreError> {
        self.outcome()
    }
}

fn caller() -> Identity {
    Identity::Client(autharie_auth::Client {
        id: "me".to_string(),
        client_id: "somebody".to_string(),
        roles: vec![],
        scopes: vec![],
        act: None,
    })
}

fn code() -> TierCode {
    TierCode::parse("editor-offer").unwrap()
}

fn new_offer() -> NewOffer {
    NewOffer {
        code: code(),
        name: "Editor offer".to_string(),
        description: Some("From the editor".to_string()),
        price: Money::from_minor(4900),
        vat_rate_bp: 0,
        unit: BillingUnit::PerDeploymentMonth,
        limits: TierLimits {
            deployments: Some(1),
            mcp_servers: Some(2),
            ..TierLimits::default()
        },
        profile: Offer::Free,
        availability: OfferVisibility::Hidden,
    }
}

async fn subscribe(
    tx: &SharedTx<'_>,
    deployment: DeploymentId,
    tier: &str,
    open: bool,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_subscriptions \
         (id, organisation_id, deployment_id, tier_code, monthly_price_minor, offer, features, \
          starts_at, ends_at) \
         VALUES ($1, $2, $3, $4, 0, 'free', '{mfa}', '2026-11-01T00:00:00Z', \
                 CASE WHEN $5 THEN NULL ELSE '2026-11-15T00:00:00Z'::timestamptz END)",
    )
    .bind(Uuid::new_v4())
    .bind(Uuid::new_v4())
    .bind(deployment.0)
    .bind(tier)
    .bind(open)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(())
}

#[tokio::test]
async fn an_offer_is_stored_updated_counted_and_deleted() {
    let Some(()) = scratch(async |tx| {
        let service = OfferAdminServiceImpl::new(
            PostgresTierRepository::new(&tx),
            Catalogue::working(),
            Operator,
            PostgresFleetAuditRepository::new(&tx),
        );
        let tiers = PostgresTierRepository::new(&tx);

        let created = service.create_offer(caller(), new_offer()).await?;
        assert_eq!(tiers.find(&code()).await?, Some(created.clone()));
        assert!(!created.legacy);
        assert_eq!(created.limits.mcp_servers, Some(2));
        assert_eq!(
            created.catalogue.as_ref().unwrap().price.as_str(),
            "price_1"
        );

        let repriced = service
            .update_offer(
                caller(),
                code(),
                OfferChanges {
                    price: Some(Money::from_minor(9900)),
                    description: Some(None),
                    ..OfferChanges::default()
                },
            )
            .await?;
        assert_eq!(tiers.find(&code()).await?, Some(repriced.clone()));
        assert_eq!(repriced.monthly_price, Money::from_minor(9900));
        assert_eq!(repriced.description, None);
        assert_eq!(
            repriced.catalogue.as_ref().unwrap().price.as_str(),
            "price_2"
        );

        let deployment = DeploymentId(Uuid::new_v4());
        subscribe(&tx, deployment, "editor-offer", true).await?;
        subscribe(&tx, DeploymentId(Uuid::new_v4()), "editor-offer", false).await?;
        assert_eq!(tiers.count_open_subscriptions(&code()).await?, 1);

        let refused = service.delete_offer(caller(), code()).await;
        assert!(matches!(
            refused,
            Err(CoreError::Billing(BillingError::OfferInUse {
                subscriptions: 1,
                ..
            }))
        ));
        assert!(tiers.find(&code()).await?.is_some());

        {
            let mut guard = tx.lock().await;
            sqlx::query(
                "DELETE FROM billing_subscriptions \
                 WHERE tier_code = 'editor-offer' AND ends_at IS NULL",
            )
            .execute(&mut ***guard)
            .await
            .map_err(map_err)?;
        }
        assert_eq!(tiers.count_past_subscriptions(&code()).await?, 1);
        let refused = service.delete_offer(caller(), code()).await;
        assert!(matches!(
            refused,
            Err(CoreError::Billing(BillingError::OfferHasHistory {
                subscriptions: 1,
                ..
            }))
        ));
        assert!(tiers.find(&code()).await?.is_some());

        {
            let mut guard = tx.lock().await;
            sqlx::query("DELETE FROM billing_subscriptions WHERE tier_code = 'editor-offer'")
                .execute(&mut ***guard)
                .await
                .map_err(map_err)?;
        }
        service.delete_offer(caller(), code()).await?;
        assert_eq!(tiers.find(&code()).await?, None);

        Ok(())
    })
    .await
    else {
        return;
    };
}

#[tokio::test]
async fn creating_updating_and_deleting_an_offer_each_leave_an_entry_in_the_fleet_trail() {
    let Some(()) = scratch(async |tx| {
        let service = OfferAdminServiceImpl::new(
            PostgresTierRepository::new(&tx),
            Catalogue::working(),
            Operator,
            PostgresFleetAuditRepository::new(&tx),
        );
        let agent = Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: Some(autharie_auth::Actor {
                sub: None,
                client_id: Some("ops-agent".to_string()),
            }),
            id: "operator-1".to_string(),
            username: "operator".to_string(),
            email: None,
            name: None,
            roles: vec![],
        });

        service.create_offer(agent.clone(), new_offer()).await?;
        service
            .update_offer(
                agent.clone(),
                code(),
                OfferChanges {
                    name: Some("Renamed".to_string()),
                    ..OfferChanges::default()
                },
            )
            .await?;
        service.delete_offer(agent, code()).await?;

        let trail = PostgresFleetAuditRepository::new(&tx)
            .list(None, 200)
            .await?;
        let mut mine: Vec<_> = trail
            .entries
            .iter()
            .filter(|entry| entry.target == FleetTarget::Offer { code: code() })
            .collect();
        mine.sort_by_key(|entry| entry.recorded_at);

        assert_eq!(
            mine.iter().map(|entry| entry.action).collect::<Vec<_>>(),
            [
                FleetAuditAction::OfferCreated,
                FleetAuditAction::OfferUpdated,
                FleetAuditAction::OfferDeleted
            ]
        );
        for entry in &mine {
            assert_eq!(
                entry.actor,
                FleetActor::Operator {
                    subject: "operator-1".to_string(),
                    agent: Some("ops-agent".to_string()),
                }
            );
        }
        let updated = mine[1].change.as_ref().expect("a change");
        assert_eq!(updated.before()["name"], "Editor offer");
        assert_eq!(updated.after()["name"], "Renamed");

        Ok(())
    })
    .await
    else {
        return;
    };
}

#[tokio::test]
async fn a_catalogue_failure_leaves_no_entry_in_the_fleet_trail() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome = with_tx(&pool, map_err, async |tx| {
        let trail = PostgresFleetAuditRepository::new(&tx);
        let failing = OfferAdminServiceImpl::new(
            PostgresTierRepository::new(&tx),
            Catalogue::failing(),
            Operator,
            PostgresFleetAuditRepository::new(&tx),
        );

        assert!(failing.create_offer(caller(), new_offer()).await.is_err());

        let entries = trail.list(None, 200).await?.entries;
        assert!(
            entries
                .iter()
                .all(|entry| entry.target != FleetTarget::Offer { code: code() })
        );
        Err::<(), _>(CoreError::InternalError("rolled back".to_string()))
    })
    .await;

    assert!(outcome.is_err());
}

#[tokio::test]
async fn an_availability_is_stored_and_read_back() {
    let Some(()) = scratch(async |tx| {
        let service = OfferAdminServiceImpl::new(
            PostgresTierRepository::new(&tx),
            Catalogue::working(),
            Operator,
            PostgresFleetAuditRepository::new(&tx),
        );
        let tiers = PostgresTierRepository::new(&tx);

        let created = service
            .create_offer(
                caller(),
                NewOffer {
                    availability: OfferVisibility::Hidden,
                    ..new_offer()
                },
            )
            .await?;
        assert_eq!(created.availability, OfferVisibility::Hidden);
        assert_eq!(
            tiers.find(&code()).await?.map(|tier| tier.availability),
            Some(OfferVisibility::Hidden)
        );

        let shown = service
            .update_offer(
                caller(),
                code(),
                OfferChanges {
                    availability: Some(OfferVisibility::Available),
                    ..OfferChanges::default()
                },
            )
            .await?;
        assert_eq!(shown.availability, OfferVisibility::Available);
        assert_eq!(tiers.find(&code()).await?, Some(shown));

        Ok(())
    })
    .await
    else {
        return;
    };
}

#[tokio::test]
async fn a_catalogue_failure_leaves_nothing_behind_once_the_unit_of_work_is_dropped() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome = with_tx(&pool, map_err, async |tx| {
        let tiers = PostgresTierRepository::new(&tx);
        let working = OfferAdminServiceImpl::new(
            PostgresTierRepository::new(&tx),
            Catalogue::working(),
            Operator,
            PostgresFleetAuditRepository::new(&tx),
        );
        working.create_offer(caller(), new_offer()).await?;
        assert!(tiers.find(&code()).await?.is_some());

        OfferAdminServiceImpl::new(
            PostgresTierRepository::new(&tx),
            Catalogue::failing(),
            Operator,
            PostgresFleetAuditRepository::new(&tx),
        )
        .update_offer(
            caller(),
            code(),
            OfferChanges {
                name: Some("Renamed".to_string()),
                ..OfferChanges::default()
            },
        )
        .await
        .map(|_| ())
    })
    .await;

    assert!(matches!(
        outcome,
        Err(CoreError::Billing(
            BillingError::CatalogueUnavailable { .. }
        ))
    ));

    let left = scratch(async |tx| PostgresTierRepository::new(&tx).find(&code()).await)
        .await
        .expect("the database is set");
    assert_eq!(left, None);
}

#[tokio::test]
async fn the_migration_keeps_the_legacy_rows_legacy_and_their_quotas_unchanged() {
    let Some(()) = scratch(async |tx| {
        let tiers = PostgresTierRepository::new(&tx).list().await?;
        let legacy: Vec<_> = tiers
            .iter()
            .filter(|tier| tier.code.as_str().starts_with("legacy-"))
            .collect();
        assert_eq!(legacy.len(), 5);
        for tier in &legacy {
            assert!(tier.legacy, "{}", tier.code);
            assert_eq!(tier.limits, TierLimits::default(), "{}", tier.code);
            assert_eq!(tier.catalogue, None, "{}", tier.code);
            assert_eq!(tier.enforced_limits(), None, "{}", tier.code);
        }

        let quotas = PostgresQuotaRepository::new(&tx);
        let on_legacy = DeploymentId(Uuid::new_v4());
        subscribe(&tx, on_legacy, "legacy-standard", true).await?;
        assert_eq!(quotas.deployment_tier_limits(on_legacy).await?, None);

        let service = OfferAdminServiceImpl::new(
            PostgresTierRepository::new(&tx),
            Catalogue::working(),
            Operator,
            PostgresFleetAuditRepository::new(&tx),
        );
        service.create_offer(caller(), new_offer()).await?;
        let on_editor = DeploymentId(Uuid::new_v4());
        let ended = DeploymentId(Uuid::new_v4());
        subscribe(&tx, on_editor, "editor-offer", true).await?;
        subscribe(&tx, ended, "editor-offer", false).await?;
        assert_eq!(
            quotas.deployment_tier_limits(on_editor).await?,
            Some(new_offer().limits)
        );
        assert_eq!(quotas.deployment_tier_limits(ended).await?, None);
        assert_eq!(
            quotas
                .deployment_tier_limits(DeploymentId(Uuid::new_v4()))
                .await?,
            None
        );

        Ok(())
    })
    .await
    else {
        return;
    };
}
