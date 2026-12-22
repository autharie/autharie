use std::{collections::BTreeSet, future::Future};

use autharie_auth::Identity;
use chrono::Utc;
use serde_json::json;

use crate::{
    CoreError,
    audit::{
        AuditChange,
        fleet::{
            FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
            ports::FleetAuditRepository, service::fleet_actor,
        },
    },
    billing::{
        BillingError, BillingUnit, CatalogueOffer, CatalogueRefs, Hosting, Money, OfferVisibility,
        PaymentCatalogue, Tier, TierCode, TierLimits, ports::TierRepository,
    },
    deployments::DeploymentKind,
    generate_uuid_v7,
    offers::Offer,
    organisation::features::IamFeature,
    platform::{PlatformRight, ports::PlatformPolicy},
};

/// 20 %, the French rate, when an offer does not say.
pub const DEFAULT_VAT_RATE_BP: u32 = 2_000;
const MAX_VAT_RATE_BP: u32 = 10_000;
const NAME_MAX_LEN: usize = 100;
const DESCRIPTION_MAX_LEN: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferOverview {
    pub tier: Tier,
    pub subscriptions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOffer {
    pub code: TierCode,
    pub name: String,
    pub description: Option<String>,
    /// The monthly price excluding tax.
    pub price: Money,
    /// The VAT rate of the offer, in basis points (2000 is 20 %).
    pub vat_rate_bp: u32,
    pub unit: BillingUnit,
    pub limits: TierLimits,
    pub profile: Offer,
    pub availability: OfferVisibility,
}

/// `description: Some(None)` clears the description, `None` leaves it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OfferChanges {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub price: Option<Money>,
    pub vat_rate_bp: Option<u32>,
    pub limits: Option<TierLimits>,
    pub availability: Option<OfferVisibility>,
}

fn invalid(field: &'static str, reason: &'static str) -> BillingError {
    BillingError::InvalidOffer { field, reason }
}

fn valid_name(raw: &str) -> Result<String, BillingError> {
    let name = raw.trim();

    if name.is_empty() || name.chars().count() > NAME_MAX_LEN {
        return Err(invalid("name", "must be 1 to 100 characters"));
    }

    Ok(name.to_string())
}

fn valid_description(raw: Option<&str>) -> Result<Option<String>, BillingError> {
    let Some(description) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };

    if description.chars().count() > DESCRIPTION_MAX_LEN {
        return Err(invalid("description", "must be at most 500 characters"));
    }

    Ok(Some(description.to_string()))
}

fn valid_vat_rate(basis_points: u32) -> Result<u32, BillingError> {
    if basis_points > MAX_VAT_RATE_BP {
        return Err(invalid("vat_rate", "must be between 0 and 100 percent"));
    }

    Ok(basis_points)
}

fn valid_price(price: Money) -> Result<Money, BillingError> {
    if price.minor() < 0 {
        return Err(invalid("price", "must not be negative"));
    }

    Ok(price)
}

impl NewOffer {
    pub fn into_tier(self) -> Result<Tier, BillingError> {
        if self.profile.is_retired() {
            return Err(BillingError::RetiredOffer {
                offer: self.profile.to_string(),
            });
        }
        let entered = valid_price(self.price)?;
        let vat_rate_bp = valid_vat_rate(self.vat_rate_bp)?;

        Ok(Tier {
            code: self.code,
            name: valid_name(&self.name)?,
            monthly_price: entered.with_tax(vat_rate_bp),
            entered_price: entered,
            vat_rate_bp,
            offer: self.profile,
            features: IamFeature::ALL.into_iter().collect::<BTreeSet<_>>(),
            engines: vec![DeploymentKind::Ferriskey],
            hostings: vec![Hosting::Shared],
            availability: self.availability,
            description: valid_description(self.description.as_deref())?,
            unit: self.unit,
            limits: self.limits,
            legacy: false,
            catalogue: None,
        })
    }
}

impl OfferChanges {
    fn applied_to(self, tier: &Tier) -> Result<Tier, BillingError> {
        let mut changed = tier.clone();

        if let Some(name) = &self.name {
            changed.name = valid_name(name)?;
        }
        if let Some(description) = &self.description {
            changed.description = valid_description(description.as_deref())?;
        }
        if let Some(price) = self.price {
            changed.entered_price = valid_price(price)?;
        }
        if let Some(vat_rate_bp) = self.vat_rate_bp {
            changed.vat_rate_bp = valid_vat_rate(vat_rate_bp)?;
        }
        if self.price.is_some() || self.vat_rate_bp.is_some() {
            changed.monthly_price = changed.entered_price.with_tax(changed.vat_rate_bp);
        }
        if let Some(limits) = self.limits {
            changed.limits = limits;
        }
        if let Some(availability) = self.availability {
            changed.availability = availability;
        }

        Ok(changed)
    }
}

fn catalogue_offer(tier: &Tier) -> CatalogueOffer {
    CatalogueOffer {
        code: tier.code.clone(),
        name: tier.name.clone(),
        description: tier.description.clone(),
        price: tier.monthly_price,
        price_excluding_tax: tier.entered_price,
        vat_rate_bp: tier.vat_rate_bp,
        unit: tier.unit,
    }
}

/// What an entry says an offer was, limited to what an operator can change
/// and what the customer is charged. The provider's references are left out:
/// they say nothing about a decision and are not the operator's to read.
fn snapshot(tier: &Tier) -> serde_json::Value {
    json!({
        "name": tier.name,
        "description": tier.description,
        "price_minor": tier.entered_price.minor(),
        "vat_rate_bp": tier.vat_rate_bp,
        "unit": tier.unit,
        "limits": tier.limits,
        "profile": tier.offer,
        "availability": tier.availability,
    })
}

fn unavailable(error: CoreError) -> CoreError {
    BillingError::CatalogueUnavailable {
        message: error.to_string(),
    }
    .into()
}

fn editable(tier: Option<Tier>, code: &TierCode) -> Result<Tier, BillingError> {
    let tier = tier.ok_or_else(|| BillingError::OfferNotFound {
        code: code.to_string(),
    })?;

    if tier.legacy {
        return Err(BillingError::OfferIsLegacy {
            code: code.to_string(),
        });
    }

    Ok(tier)
}

pub trait OfferAdminService: Send + Sync {
    fn list_offers(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<Vec<OfferOverview>, CoreError>> + Send;

    fn create_offer(
        &self,
        identity: Identity,
        offer: NewOffer,
    ) -> impl Future<Output = Result<Tier, CoreError>> + Send;

    fn update_offer(
        &self,
        identity: Identity,
        code: TierCode,
        changes: OfferChanges,
    ) -> impl Future<Output = Result<Tier, CoreError>> + Send;

    fn delete_offer(
        &self,
        identity: Identity,
        code: TierCode,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn list_selectable_offers(&self) -> impl Future<Output = Result<Vec<Tier>, CoreError>> + Send;
}

/// The repository must belong to the caller's unit of work: an update writes the
/// row before it calls the catalogue, and a catalogue failure returns an error
/// so that the unit of work rolls the row back.
///
/// The same goes for the fleet trail's: an entry that outlived a rolled-back
/// change would be an account of something that never happened.
pub struct OfferAdminServiceImpl<T, C, P, FA>
where
    T: TierRepository,
    C: PaymentCatalogue,
    P: PlatformPolicy,
    FA: FleetAuditRepository,
{
    tiers: T,
    catalogue: C,
    policy: P,
    fleet_audit: FA,
}

impl<T, C, P, FA> OfferAdminServiceImpl<T, C, P, FA>
where
    T: TierRepository,
    C: PaymentCatalogue,
    P: PlatformPolicy,
    FA: FleetAuditRepository,
{
    pub fn new(tiers: T, catalogue: C, policy: P, fleet_audit: FA) -> Self {
        Self {
            tiers,
            catalogue,
            policy,
            fleet_audit,
        }
    }

    async fn record(
        &self,
        identity: &Identity,
        action: FleetAuditAction,
        code: &TierCode,
        before: serde_json::Value,
        after: serde_json::Value,
    ) -> Result<(), CoreError> {
        self.fleet_audit
            .append(FleetAuditEntry::record(
                FleetAuditEntryId(generate_uuid_v7()),
                fleet_actor(identity),
                action,
                FleetTarget::Offer { code: code.clone() },
                Some(AuditChange::new(before, after)?),
                Utc::now(),
            ))
            .await
    }

    async fn push_to_catalogue(&self, before: &Tier, after: &mut Tier) -> Result<(), CoreError> {
        let Some(refs) = after.catalogue.clone() else {
            let refs = self
                .catalogue
                .create_offer(&catalogue_offer(after))
                .await
                .map_err(unavailable)?;
            after.catalogue = Some(refs);
            return self.tiers.update(after).await;
        };

        if before.name != after.name || before.description != after.description {
            self.catalogue
                .update_details(&refs, &after.name, after.description.as_deref())
                .await
                .map_err(unavailable)?;
        }

        if before.monthly_price != after.monthly_price
            || before.entered_price != after.entered_price
            || before.vat_rate_bp != after.vat_rate_bp
        {
            let price = self
                .catalogue
                .replace_price(&refs, &catalogue_offer(after))
                .await
                .map_err(unavailable)?;
            after.catalogue = Some(CatalogueRefs {
                product: refs.product,
                price,
            });
            return self.tiers.update(after).await;
        }

        Ok(())
    }
}

impl<T, C, P, FA> OfferAdminService for OfferAdminServiceImpl<T, C, P, FA>
where
    T: TierRepository,
    C: PaymentCatalogue,
    P: PlatformPolicy,
    FA: FleetAuditRepository,
{
    async fn list_offers(&self, identity: Identity) -> Result<Vec<OfferOverview>, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        let tiers = self.tiers.list().await?;
        let mut overviews = Vec::with_capacity(tiers.len());

        for tier in tiers {
            let subscriptions = self.tiers.count_open_subscriptions(&tier.code).await?;
            overviews.push(OfferOverview {
                tier,
                subscriptions,
            });
        }

        Ok(overviews)
    }

    async fn create_offer(&self, identity: Identity, offer: NewOffer) -> Result<Tier, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut tier = offer.into_tier()?;

        if self.tiers.find(&tier.code).await?.is_some() {
            return Err(BillingError::OfferCodeTaken {
                code: tier.code.to_string(),
            }
            .into());
        }

        tier.catalogue = Some(
            self.catalogue
                .create_offer(&catalogue_offer(&tier))
                .await
                .map_err(unavailable)?,
        );

        self.tiers.insert(&tier).await?;
        self.record(
            &identity,
            FleetAuditAction::OfferCreated,
            &tier.code,
            json!({}),
            snapshot(&tier),
        )
        .await?;

        Ok(tier)
    }

    async fn update_offer(
        &self,
        identity: Identity,
        code: TierCode,
        changes: OfferChanges,
    ) -> Result<Tier, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let before = editable(self.tiers.find(&code).await?, &code)?;
        let mut after = changes.applied_to(&before)?;

        if after == before {
            return Ok(before);
        }

        self.tiers.update(&after).await?;
        self.push_to_catalogue(&before, &mut after).await?;
        self.record(
            &identity,
            FleetAuditAction::OfferUpdated,
            &code,
            snapshot(&before),
            snapshot(&after),
        )
        .await?;

        Ok(after)
    }

    async fn delete_offer(&self, identity: Identity, code: TierCode) -> Result<(), CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let tier = editable(self.tiers.find(&code).await?, &code)?;

        let subscriptions = self.tiers.count_open_subscriptions(&code).await?;
        if subscriptions > 0 {
            return Err(BillingError::OfferInUse {
                code: code.to_string(),
                subscriptions,
            }
            .into());
        }

        let subscriptions = self.tiers.count_past_subscriptions(&code).await?;
        if subscriptions > 0 {
            return Err(BillingError::OfferHasHistory {
                code: code.to_string(),
                subscriptions,
            }
            .into());
        }

        // The row goes first: if it cannot go, the catalogue is untouched, and
        // if the catalogue refuses, the unit of work brings the row back.
        self.tiers.delete(&code).await?;
        if let Some(refs) = &tier.catalogue {
            self.catalogue
                .archive_offer(refs)
                .await
                .map_err(unavailable)?;
        }

        self.record(
            &identity,
            FleetAuditAction::OfferDeleted,
            &code,
            snapshot(&tier),
            json!({}),
        )
        .await
    }

    async fn list_selectable_offers(&self) -> Result<Vec<Tier>, CoreError> {
        Ok(self
            .tiers
            .list()
            .await?
            .into_iter()
            .filter(|tier| tier.is_selectable() && !tier.legacy)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fmt::Debug,
        sync::{Arc, Mutex},
    };

    use super::*;
    use crate::{
        audit::fleet::{FleetActor, fixtures::Recording},
        billing::{ProviderPriceId, ProviderProductId, ports::MockTierRepository},
        platform::PlatformRights,
    };

    type Log = Arc<Mutex<Vec<String>>>;

    #[derive(Clone, Default)]
    struct Catalogue {
        log: Log,
        failing: bool,
    }

    impl Catalogue {
        fn failing(log: &Log) -> Self {
            Self {
                log: Arc::clone(log),
                failing: true,
            }
        }

        fn working(log: &Log) -> Self {
            Self {
                log: Arc::clone(log),
                failing: false,
            }
        }

        fn record(&self, entry: String) -> Result<(), CoreError> {
            self.log.lock().unwrap().push(entry);

            if self.failing { Err(down()) } else { Ok(()) }
        }
    }

    impl PaymentCatalogue for Catalogue {
        async fn create_offer(&self, offer: &CatalogueOffer) -> Result<CatalogueRefs, CoreError> {
            self.record(format!(
                "create {} {} {:?} {} {}",
                offer.code,
                offer.name,
                offer.description,
                offer.price.minor(),
                offer.unit
            ))?;
            Ok(refs())
        }

        async fn update_details(
            &self,
            refs: &CatalogueRefs,
            name: &str,
            description: Option<&str>,
        ) -> Result<(), CoreError> {
            self.record(format!("details {} {name} {description:?}", refs.product))
        }

        async fn replace_price(
            &self,
            refs: &CatalogueRefs,
            offer: &CatalogueOffer,
        ) -> Result<ProviderPriceId, CoreError> {
            self.record(format!("price {} {}", refs.price, offer.price.minor()))?;
            Ok(ProviderPriceId::new("price_2"))
        }

        async fn archive_offer(&self, refs: &CatalogueRefs) -> Result<(), CoreError> {
            self.record(format!("archive {} {}", refs.product, refs.price))
        }
    }

    struct Holding(PlatformRights);

    impl PlatformPolicy for Holding {
        async fn require(
            &self,
            _identity: Identity,
            right: PlatformRight,
        ) -> Result<(), CoreError> {
            if self.0.holds(right) {
                return Ok(());
            }

            Err(CoreError::MissingPlatformRight {
                right: right.to_string(),
            })
        }

        async fn rights_of(&self, _identity: Identity) -> Result<PlatformRights, CoreError> {
            Ok(self.0.clone())
        }
    }

    fn operator() -> Holding {
        Holding(PlatformRights::of([
            PlatformRight::ViewEstate,
            PlatformRight::OperateFleet,
        ]))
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
        TierCode::parse("pro-2026").unwrap()
    }

    fn refs() -> CatalogueRefs {
        CatalogueRefs {
            product: ProviderProductId::new("prod_1"),
            price: ProviderPriceId::new("price_1"),
        }
    }

    fn new_offer() -> NewOffer {
        NewOffer {
            code: code(),
            name: "Pro".to_string(),
            description: Some("For teams".to_string()),
            price: Money::from_minor(4900),
            vat_rate_bp: 0,
            unit: crate::billing::BillingUnit::PerDeploymentMonth,
            limits: TierLimits {
                deployments: Some(1),
                ..TierLimits::default()
            },
            profile: Offer::Free,
            availability: OfferVisibility::Available,
        }
    }

    fn stored() -> Tier {
        Tier {
            catalogue: Some(refs()),
            ..new_offer().into_tier().unwrap()
        }
    }

    fn legacy() -> Tier {
        Tier {
            legacy: true,
            code: TierCode::legacy(Offer::Free),
            ..stored()
        }
    }

    fn down() -> CoreError {
        CoreError::Billing(BillingError::Provider {
            reason: "timeout".to_string(),
        })
    }

    fn new_log() -> Log {
        Log::default()
    }

    fn entries(log: &Log) -> Vec<String> {
        log.lock().unwrap().clone()
    }

    fn service(
        tiers: MockTierRepository,
        catalogue: Catalogue,
        holding: Holding,
    ) -> OfferAdminServiceImpl<MockTierRepository, Catalogue, Holding, Recording> {
        OfferAdminServiceImpl::new(tiers, catalogue, holding, Recording::new())
    }

    fn recorded(
        tiers: MockTierRepository,
        catalogue: Catalogue,
    ) -> (
        OfferAdminServiceImpl<MockTierRepository, Catalogue, Holding, Recording>,
        Recording,
    ) {
        let trail = Recording::new();

        (
            OfferAdminServiceImpl::new(tiers, catalogue, operator(), trail.clone()),
            trail,
        )
    }

    fn idle() -> OfferAdminServiceImpl<MockTierRepository, Catalogue, Holding, Recording> {
        service(MockTierRepository::new(), Catalogue::default(), operator())
    }

    fn finding(tiers: &mut MockTierRepository, found: Option<Tier>) {
        tiers.expect_find().returning(move |_| {
            let found = found.clone();
            Box::pin(async move { Ok(found) })
        });
    }

    fn writing(tiers: &mut MockTierRepository, log: &Log) {
        let inserts = Arc::clone(log);
        tiers.expect_insert().returning(move |tier| {
            inserts.lock().unwrap().push(format!(
                "insert {} {:?}",
                tier.code,
                tier.catalogue.as_ref().map(|refs| refs.price.to_string())
            ));
            Box::pin(async { Ok(()) })
        });
        let updates = Arc::clone(log);
        tiers.expect_update().returning(move |tier| {
            updates.lock().unwrap().push(format!(
                "update {} {} {} {:?}",
                tier.code,
                tier.name,
                tier.monthly_price.minor(),
                tier.catalogue.as_ref().map(|refs| refs.price.to_string())
            ));
            Box::pin(async { Ok(()) })
        });
        let deletes = Arc::clone(log);
        tiers.expect_delete().returning(move |code| {
            deletes.lock().unwrap().push(format!("delete {code}"));
            Box::pin(async { Ok(()) })
        });
    }

    fn counting(tiers: &mut MockTierRepository, count: usize) {
        tiers
            .expect_count_open_subscriptions()
            .returning(move |_| Box::pin(async move { Ok(count) }));
        tiers
            .expect_count_past_subscriptions()
            .returning(|_| Box::pin(async { Ok(0) }));
    }

    fn billing_error<T: Debug>(outcome: Result<T, CoreError>) -> BillingError {
        match outcome {
            Err(CoreError::Billing(error)) => error,
            other => panic!("expected a billing error, got {other:?}"),
        }
    }

    fn refused<T: Debug>(outcome: Result<T, CoreError>) -> String {
        match outcome {
            Err(CoreError::MissingPlatformRight { right }) => right,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn unavailable_message<T: Debug>(outcome: Result<T, CoreError>) -> bool {
        matches!(
            billing_error(outcome),
            BillingError::CatalogueUnavailable { .. }
        )
    }

    /// @offer-editor-A1
    #[tokio::test]
    async fn creating_an_offer_calls_the_catalogue_first_then_inserts_the_row() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, None);
        writing(&mut tiers, &log);

        let created = service(tiers, Catalogue::working(&log), operator())
            .create_offer(caller(), new_offer())
            .await
            .unwrap();

        assert_eq!(
            entries(&log),
            [
                "create pro-2026 Pro Some(\"For teams\") 4900 per_deployment_month",
                "insert pro-2026 Some(\"price_1\")"
            ]
        );
        assert_eq!(created, stored());
        assert!(!created.legacy);
        assert_eq!(created.engines, [DeploymentKind::Ferriskey]);
        assert_eq!(created.hostings, [Hosting::Shared]);
        assert_eq!(created.offer, Offer::Free);
    }

    /// @offer-pricing-A1
    #[test]
    fn a_price_excluding_tax_and_a_vat_rate_give_the_price_including_tax() {
        let tier = NewOffer {
            price: Money::from_minor(1000),
            vat_rate_bp: 2_000,
            ..new_offer()
        }
        .into_tier()
        .unwrap();

        assert_eq!(tier.entered_price, Money::from_minor(1000));
        assert_eq!(tier.vat_rate_bp, 2_000);
        assert_eq!(tier.monthly_price, Money::from_minor(1200));
    }

    /// @offer-pricing-A6
    #[tokio::test]
    async fn the_provider_is_told_the_price_including_tax() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, None);
        writing(&mut tiers, &log);

        service(tiers, Catalogue::working(&log), operator())
            .create_offer(
                caller(),
                NewOffer {
                    price: Money::from_minor(10_000),
                    vat_rate_bp: 2_000,
                    ..new_offer()
                },
            )
            .await
            .unwrap();

        assert!(
            entries(&log)[0].contains(" 12000 "),
            "the catalogue got the price with the tax: {:?}",
            entries(&log)
        );
    }

    /// @offer-pricing-A2
    #[test]
    fn the_vat_rate_is_the_offers_own_and_may_be_zero_or_any_rate() {
        let at = |bp| {
            NewOffer {
                price: Money::from_minor(10_000),
                vat_rate_bp: bp,
                ..new_offer()
            }
            .into_tier()
            .unwrap()
            .monthly_price
        };

        assert_eq!(at(0), Money::from_minor(10_000));
        assert_eq!(at(550), Money::from_minor(10_550));
        assert_eq!(at(2_000), Money::from_minor(12_000));
    }

    #[test]
    fn a_vat_rate_above_a_hundred_percent_is_refused() {
        let refused = NewOffer {
            vat_rate_bp: 10_001,
            ..new_offer()
        }
        .into_tier();

        assert!(matches!(
            refused,
            Err(BillingError::InvalidOffer {
                field: "vat_rate",
                ..
            })
        ));
    }

    /// @offer-pricing-A5
    #[test]
    fn changing_the_price_or_the_rate_recomputes_what_is_charged_and_keeps_the_unit() {
        let before = NewOffer {
            price: Money::from_minor(1000),
            vat_rate_bp: 2_000,
            unit: BillingUnit::PerDeploymentHour,
            ..new_offer()
        }
        .into_tier()
        .unwrap();

        let dearer = OfferChanges {
            price: Some(Money::from_minor(2000)),
            ..OfferChanges::default()
        }
        .applied_to(&before)
        .unwrap();
        let taxed = OfferChanges {
            vat_rate_bp: Some(1_000),
            ..OfferChanges::default()
        }
        .applied_to(&before)
        .unwrap();

        assert_eq!(dearer.unit, BillingUnit::PerDeploymentHour);
        assert_eq!(dearer.monthly_price, Money::from_minor(2400));
        assert_eq!(taxed.entered_price, Money::from_minor(1000));
        assert_eq!(taxed.monthly_price, Money::from_minor(1100));
    }

    /// @spec-oplace-1
    #[test]
    fn an_offer_without_a_data_plane_is_created_available() {
        let tier = new_offer().into_tier().unwrap();

        assert_eq!(tier.availability, OfferVisibility::Available);
        assert!(tier.is_selectable());
    }

    /// @spec-offers-7
    #[tokio::test]
    async fn a_tier_on_a_retired_offer_is_refused_before_the_catalogue_is_called() {
        for profile in [
            Offer::Sandbox,
            Offer::Standard,
            Offer::Scale,
            Offer::Private,
        ] {
            let log = new_log();

            let refused = service(
                MockTierRepository::new(),
                Catalogue::working(&log),
                operator(),
            )
            .create_offer(
                caller(),
                NewOffer {
                    profile,
                    ..new_offer()
                },
            )
            .await;

            assert!(
                matches!(
                    billing_error(refused),
                    BillingError::RetiredOffer { ref offer } if *offer == profile.to_string()
                ),
                "{profile}"
            );
            assert!(entries(&log).is_empty(), "nothing reached the provider");
        }
    }

    #[tokio::test]
    async fn a_tier_that_already_sits_on_a_retired_offer_can_still_be_updated() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(
            &mut tiers,
            Some(Tier {
                offer: Offer::Standard,
                ..stored()
            }),
        );
        writing(&mut tiers, &log);

        let updated = service(tiers, Catalogue::working(&log), operator())
            .update_offer(
                caller(),
                code(),
                OfferChanges {
                    limits: Some(TierLimits {
                        deployments: Some(2),
                        ..TierLimits::default()
                    }),
                    ..OfferChanges::default()
                },
            )
            .await
            .expect("a retired offer keeps its tiers editable");

        assert_eq!(updated.offer, Offer::Standard);
    }

    /// @spec-offers-9
    #[test]
    fn an_available_starter_tier_is_selectable() {
        let tier = NewOffer {
            profile: Offer::Starter,
            ..new_offer()
        }
        .into_tier()
        .expect("the platform builds the cluster");

        assert!(tier.is_selectable());
    }

    #[test]
    fn an_editor_offer_has_every_feature_like_the_legacy_rows() {
        assert_eq!(
            new_offer().into_tier().unwrap().features,
            IamFeature::ALL.into_iter().collect::<BTreeSet<_>>()
        );
    }

    #[tokio::test]
    async fn a_code_already_taken_is_refused_before_the_catalogue_is_called() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        writing(&mut tiers, &log);

        let outcome = service(tiers, Catalogue::working(&log), operator())
            .create_offer(caller(), new_offer())
            .await;

        assert_eq!(
            billing_error(outcome),
            BillingError::OfferCodeTaken {
                code: "pro-2026".to_string()
            }
        );
        assert!(entries(&log).is_empty());
    }

    #[tokio::test]
    async fn a_malformed_field_is_refused_naming_the_field() {
        for (offer, field) in [
            (
                NewOffer {
                    name: "   ".to_string(),
                    ..new_offer()
                },
                "name",
            ),
            (
                NewOffer {
                    name: "n".repeat(101),
                    ..new_offer()
                },
                "name",
            ),
            (
                NewOffer {
                    description: Some("d".repeat(501)),
                    ..new_offer()
                },
                "description",
            ),
            (
                NewOffer {
                    price: Money::from_minor(-1),
                    ..new_offer()
                },
                "price",
            ),
        ] {
            let outcome = idle().create_offer(caller(), offer).await;

            assert!(
                matches!(
                    billing_error(outcome),
                    BillingError::InvalidOffer { field: found, .. } if found == field
                ),
                "{field}"
            );
        }
    }

    #[test]
    fn a_name_is_trimmed_and_a_blank_description_is_none() {
        let tier = NewOffer {
            name: "  Pro  ".to_string(),
            description: Some("  ".to_string()),
            price: Money::ZERO,
            ..new_offer()
        }
        .into_tier()
        .unwrap();

        assert_eq!(tier.name, "Pro");
        assert_eq!(tier.description, None);
    }

    #[tokio::test]
    async fn deleting_an_offer_past_subscriptions_refer_to_is_refused_before_the_catalogue() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        tiers
            .expect_count_open_subscriptions()
            .returning(|_| Box::pin(async { Ok(0) }));
        tiers
            .expect_count_past_subscriptions()
            .returning(|_| Box::pin(async { Ok(4) }));
        writing(&mut tiers, &log);

        let outcome = service(tiers, Catalogue::working(&log), operator())
            .delete_offer(caller(), code())
            .await;

        assert_eq!(
            billing_error(outcome),
            BillingError::OfferHasHistory {
                code: "pro-2026".to_string(),
                subscriptions: 4
            }
        );
        assert!(entries(&log).is_empty());
    }

    #[tokio::test]
    async fn an_offer_row_that_cannot_go_leaves_the_catalogue_alone() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        counting(&mut tiers, 0);
        tiers.expect_delete().returning(|_| {
            Box::pin(async { Err(CoreError::InternalError("still referenced".to_string())) })
        });

        let outcome = service(tiers, Catalogue::working(&log), operator())
            .delete_offer(caller(), code())
            .await;

        assert!(outcome.is_err());
        assert!(entries(&log).is_empty());
    }

    /// @offer-editor-A5
    #[tokio::test]
    async fn a_catalogue_failure_on_create_inserts_nothing() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, None);
        writing(&mut tiers, &log);

        let outcome = service(tiers, Catalogue::failing(&log), operator())
            .create_offer(caller(), new_offer())
            .await;

        assert!(unavailable_message(outcome));
        assert_eq!(entries(&log).len(), 1);
        assert!(entries(&log)[0].starts_with("create "));
    }

    /// @offer-editor-A5
    #[tokio::test]
    async fn a_failed_insert_after_the_catalogue_call_is_returned() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, None);
        tiers.expect_insert().returning(|_| {
            Box::pin(async {
                Err(CoreError::DatabaseError {
                    message: "down".to_string(),
                })
            })
        });

        let outcome = service(tiers, Catalogue::working(&log), operator())
            .create_offer(caller(), new_offer())
            .await;

        assert!(matches!(outcome, Err(CoreError::DatabaseError { .. })));
        assert_eq!(entries(&log).len(), 1);
    }

    /// @offer-editor-A2
    #[tokio::test]
    async fn changing_the_title_or_description_writes_the_row_then_updates_the_product() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        writing(&mut tiers, &log);

        let updated = service(tiers, Catalogue::working(&log), operator())
            .update_offer(
                caller(),
                code(),
                OfferChanges {
                    name: Some("Pro plus".to_string()),
                    description: Some(None),
                    ..OfferChanges::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(
            entries(&log),
            [
                "update pro-2026 Pro plus 4900 Some(\"price_1\")",
                "details prod_1 Pro plus None"
            ]
        );
        assert_eq!(updated.name, "Pro plus");
        assert_eq!(updated.description, None);
    }

    /// @offer-editor-A2
    #[tokio::test]
    async fn changing_the_price_replaces_the_provider_price_and_stores_the_new_id() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        writing(&mut tiers, &log);

        let updated = service(tiers, Catalogue::working(&log), operator())
            .update_offer(
                caller(),
                code(),
                OfferChanges {
                    price: Some(Money::from_minor(9900)),
                    ..OfferChanges::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(
            entries(&log),
            [
                "update pro-2026 Pro 9900 Some(\"price_1\")",
                "price price_1 9900",
                "update pro-2026 Pro 9900 Some(\"price_2\")"
            ]
        );
        assert_eq!(updated.monthly_price, Money::from_minor(9900));
        assert_eq!(
            updated.catalogue,
            Some(CatalogueRefs {
                product: ProviderProductId::new("prod_1"),
                price: ProviderPriceId::new("price_2"),
            })
        );
    }

    #[tokio::test]
    async fn changing_only_limits_or_availability_does_not_call_the_catalogue() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        writing(&mut tiers, &log);

        let updated = service(tiers, Catalogue::failing(&log), operator())
            .update_offer(
                caller(),
                code(),
                OfferChanges {
                    limits: Some(TierLimits::default()),
                    availability: Some(OfferVisibility::Hidden),
                    ..OfferChanges::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(entries(&log).len(), 1);
        assert_eq!(updated.availability, OfferVisibility::Hidden);
        assert_eq!(updated.limits, TierLimits::default());
    }

    #[tokio::test]
    async fn an_update_that_changes_nothing_writes_nothing() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        writing(&mut tiers, &log);

        let same = service(tiers, Catalogue::working(&log), operator())
            .update_offer(caller(), code(), OfferChanges::default())
            .await
            .unwrap();

        assert_eq!(same, stored());
        assert!(entries(&log).is_empty());
    }

    /// @offer-editor-A5
    #[tokio::test]
    async fn a_catalogue_failure_on_update_is_returned_so_the_row_is_rolled_back() {
        for changes in [
            OfferChanges {
                name: Some("Other".to_string()),
                ..OfferChanges::default()
            },
            OfferChanges {
                price: Some(Money::from_minor(1)),
                ..OfferChanges::default()
            },
        ] {
            let log = new_log();
            let mut tiers = MockTierRepository::new();
            finding(&mut tiers, Some(stored()));
            writing(&mut tiers, &log);

            let outcome = service(tiers, Catalogue::failing(&log), operator())
                .update_offer(caller(), code(), changes)
                .await;

            assert!(unavailable_message(outcome));
            assert_eq!(entries(&log).len(), 2);
        }
    }

    #[tokio::test]
    async fn an_unknown_offer_is_not_found() {
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, None);

        let outcome = service(tiers, Catalogue::default(), operator())
            .update_offer(caller(), code(), OfferChanges::default())
            .await;

        assert_eq!(
            billing_error(outcome),
            BillingError::OfferNotFound {
                code: "pro-2026".to_string()
            }
        );
    }

    #[tokio::test]
    async fn a_legacy_offer_cannot_be_edited_or_deleted() {
        let expected = BillingError::OfferIsLegacy {
            code: "pro-2026".to_string(),
        };

        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(legacy()));
        let deleted = service(tiers, Catalogue::default(), operator())
            .delete_offer(caller(), code())
            .await;
        assert_eq!(billing_error(deleted), expected);

        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(legacy()));
        let updated = service(tiers, Catalogue::default(), operator())
            .update_offer(caller(), code(), OfferChanges::default())
            .await;
        assert_eq!(billing_error(updated), expected);
    }

    /// @offer-editor-A3
    #[tokio::test]
    async fn deleting_an_unused_offer_archives_it_at_the_catalogue_then_deletes_the_row() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        counting(&mut tiers, 0);
        writing(&mut tiers, &log);

        service(tiers, Catalogue::working(&log), operator())
            .delete_offer(caller(), code())
            .await
            .unwrap();

        assert_eq!(entries(&log), ["delete pro-2026", "archive prod_1 price_1"]);
    }

    fn operator_identity(agent: Option<&str>) -> Identity {
        Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: agent.map(|client_id| autharie_auth::Actor {
                sub: None,
                client_id: Some(client_id.to_string()),
            }),
            id: "operator-1".to_string(),
            username: "operator".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    #[tokio::test]
    async fn creating_an_offer_records_it_in_the_fleet_trail_with_what_it_became() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, None);
        writing(&mut tiers, &log);
        let (service, trail) = recorded(tiers, Catalogue::working(&log));

        service.create_offer(caller(), new_offer()).await.unwrap();

        let entry = trail.only();
        assert_eq!(entry.action, FleetAuditAction::OfferCreated);
        assert_eq!(&entry.target, &FleetTarget::Offer { code: code() });
        let change = entry.change.expect("a change");
        assert_eq!(change.before(), &json!({}));
        assert_eq!(change.after()["name"], "Pro");
        assert_eq!(change.after()["price_minor"], 4900);
        assert_eq!(change.after()["availability"], "available");
    }

    #[tokio::test]
    async fn updating_an_offer_records_what_it_was_and_what_it_became() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        writing(&mut tiers, &log);
        let (service, trail) = recorded(tiers, Catalogue::working(&log));

        service
            .update_offer(
                caller(),
                code(),
                OfferChanges {
                    name: Some("Pro plus".to_string()),
                    ..OfferChanges::default()
                },
            )
            .await
            .unwrap();

        let entry = trail.only();
        assert_eq!(entry.action, FleetAuditAction::OfferUpdated);
        assert_eq!(&entry.target, &FleetTarget::Offer { code: code() });
        let change = entry.change.expect("a change");
        assert_eq!(change.before()["name"], "Pro");
        assert_eq!(change.after()["name"], "Pro plus");
    }

    #[tokio::test]
    async fn deleting_an_offer_records_what_it_was() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        counting(&mut tiers, 0);
        writing(&mut tiers, &log);
        let (service, trail) = recorded(tiers, Catalogue::working(&log));

        service.delete_offer(caller(), code()).await.unwrap();

        let entry = trail.only();
        assert_eq!(entry.action, FleetAuditAction::OfferDeleted);
        assert_eq!(&entry.target, &FleetTarget::Offer { code: code() });
        let change = entry.change.expect("a change");
        assert_eq!(change.before()["name"], "Pro");
        assert_eq!(change.after(), &json!({}));
    }

    #[tokio::test]
    async fn an_update_that_changes_nothing_records_nothing() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        writing(&mut tiers, &log);
        let (service, trail) = recorded(tiers, Catalogue::working(&log));

        service
            .update_offer(caller(), code(), OfferChanges::default())
            .await
            .unwrap();

        assert!(trail.entries().is_empty());
    }

    #[tokio::test]
    async fn a_refused_change_records_nothing() {
        let log = new_log();

        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, None);
        writing(&mut tiers, &log);
        let (service, trail) = recorded(tiers, Catalogue::failing(&log));
        assert!(service.create_offer(caller(), new_offer()).await.is_err());
        assert!(trail.entries().is_empty());

        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        counting(&mut tiers, 2);
        writing(&mut tiers, &log);
        let (service, trail) = recorded(tiers, Catalogue::working(&log));
        assert!(service.delete_offer(caller(), code()).await.is_err());
        assert!(trail.entries().is_empty());
    }

    #[tokio::test]
    async fn an_offer_changed_by_an_agent_names_the_agent_in_the_trail() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, None);
        writing(&mut tiers, &log);
        let (service, trail) = recorded(tiers, Catalogue::working(&log));

        service
            .create_offer(operator_identity(Some("ops-agent")), new_offer())
            .await
            .unwrap();

        assert_eq!(
            trail.only().actor,
            FleetActor::Operator {
                subject: "operator-1".to_string(),
                agent: Some("ops-agent".to_string()),
            }
        );
    }

    /// @offer-editor-A4
    #[tokio::test]
    async fn deleting_an_offer_with_open_subscriptions_is_refused_with_the_count() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        counting(&mut tiers, 3);
        writing(&mut tiers, &log);

        let outcome = service(tiers, Catalogue::working(&log), operator())
            .delete_offer(caller(), code())
            .await;

        assert_eq!(
            billing_error(outcome),
            BillingError::OfferInUse {
                code: "pro-2026".to_string(),
                subscriptions: 3
            }
        );
        assert!(entries(&log).is_empty());
    }

    /// @offer-editor-A5
    #[tokio::test]
    async fn a_catalogue_failure_on_delete_keeps_the_row() {
        let log = new_log();
        let mut tiers = MockTierRepository::new();
        finding(&mut tiers, Some(stored()));
        counting(&mut tiers, 0);
        writing(&mut tiers, &log);

        let outcome = service(tiers, Catalogue::failing(&log), operator())
            .delete_offer(caller(), code())
            .await;

        assert!(unavailable_message(outcome));
        assert_eq!(
            entries(&log),
            ["delete pro-2026", "archive prod_1 price_1"],
            "the error makes the unit of work bring the row back"
        );
    }

    /// @offer-editor-A6
    #[tokio::test]
    async fn without_operate_fleet_nothing_is_read_or_written() {
        let viewer = || Holding(PlatformRights::of([PlatformRight::ViewEstate]));
        let service = || service(MockTierRepository::new(), Catalogue::default(), viewer());

        assert_eq!(
            refused(service().create_offer(caller(), new_offer()).await),
            "operate_fleet"
        );
        assert_eq!(
            refused(
                service()
                    .update_offer(caller(), code(), OfferChanges::default())
                    .await
            ),
            "operate_fleet"
        );
        assert_eq!(
            refused(service().delete_offer(caller(), code()).await),
            "operate_fleet"
        );
    }

    #[tokio::test]
    async fn listing_needs_view_estate_and_counts_open_subscriptions_per_offer() {
        let nobody = Holding(PlatformRights::of([]));
        assert_eq!(
            refused(
                service(MockTierRepository::new(), Catalogue::default(), nobody)
                    .list_offers(caller())
                    .await
            ),
            "view_estate"
        );

        let mut tiers = MockTierRepository::new();
        tiers
            .expect_list()
            .returning(|| Box::pin(async { Ok(vec![legacy(), stored()]) }));
        tiers.expect_count_open_subscriptions().returning(|found| {
            let count = if found.as_str() == "pro-2026" { 2 } else { 5 };
            Box::pin(async move { Ok(count) })
        });

        let listed = service(tiers, Catalogue::default(), operator())
            .list_offers(caller())
            .await
            .unwrap();

        let counts: Vec<(&str, usize)> = listed
            .iter()
            .map(|overview| (overview.tier.code.as_str(), overview.subscriptions))
            .collect();
        assert_eq!(counts, [("legacy-free", 5), ("pro-2026", 2)]);
    }

    /// @offer-editor-A10
    #[tokio::test]
    async fn only_selectable_editor_offers_are_offered() {
        let mut tiers = MockTierRepository::new();
        tiers.expect_list().returning(|| {
            Box::pin(async {
                Ok(vec![
                    Tier {
                        availability: OfferVisibility::Available,
                        ..legacy()
                    },
                    Tier {
                        availability: OfferVisibility::Hidden,
                        code: TierCode::parse("hidden").unwrap(),
                        ..stored()
                    },
                    stored(),
                ])
            })
        });

        let offered = service(tiers, Catalogue::default(), operator())
            .list_selectable_offers()
            .await
            .unwrap();

        assert_eq!(offered, [stored()]);
    }
}
