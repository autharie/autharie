use std::iter::successors;

use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    billing::{
        BillingAccount, BillingCadence, BillingDetails, BillingError, BillingPeriod,
        BillingSuspension, CatalogueOffer, CatalogueRefs, NewOffer, OfferChanges, OfferOverview,
        PaymentCatalogue, ProviderEvent, ProviderEventKind, ProviderPriceId, Statement,
        StatementLine, StatementStatus, StockedTier, Subscription, SubscriptionTerms, Tier,
        TierCode,
        accounts::{keep_details, open_payment_method_session},
        closing::PeriodClose,
        collection::{Collection, adopt_payment_method},
        lifecycle::SubscriptionLifecycle,
        offers_admin::{OfferAdminService, OfferAdminServiceImpl},
        ports::{
            BillingAccountRepository, BillingCadenceRepository, BillingPolicy,
            BillingSuspensionRepository, PaymentProvider, ProviderEventLog, StatementRepository,
            SubscriptionRepository, SubscriptionService, TierRepository,
        },
        sending::StatementSending,
    },
    dataplane::value_objects::PlatformBuilds,
    deployments::{
        Deployment, DeploymentId,
        ports::{DeploymentPolicy, DeploymentRepository},
    },
    features::{Feature, ports::FeatureRepository},
    offers::{Offer, OfferAccess, in_stock, locations, require_open},
    organisation::{OrganisationId, ports::OrganisationRepository},
};
use autharie_macros::transactional;
use chrono::{DateTime, Utc};
use tracing::error;

use crate::{
    AutharieService,
    infrastructure::role::permissions_in,
    policy::{AuthariePolicy, PlatformRightsPolicy},
};

pub(crate) mod announce;
mod mismatch;
mod power;
mod resize;

use mismatch::InvoiceMismatch;
use power::DeploymentSwitch;
use resize::TierResize;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BillingRun {
    pub closed: usize,
    pub sent: usize,
    pub stopped: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatementView {
    Estimate {
        period: BillingPeriod,
        lines: Vec<StatementLine>,
    },
    Stored(Statement),
}

fn offer_listed(offer: Offer, enabled: &[Feature]) -> bool {
    match offer.access() {
        OfferAccess::Plan(_) => true,
        OfferAccess::Flag(feature) => enabled.contains(&feature),
    }
}

fn live_deployment(
    deployment: Option<Deployment>,
    organisation_id: OrganisationId,
    deployment_id: DeploymentId,
) -> Result<Deployment, CoreError> {
    deployment
        .filter(|deployment| {
            deployment.organisation_id == organisation_id && deployment.deleted_at.is_none()
        })
        .ok_or(CoreError::DeploymentNotFound {
            id: deployment_id.0,
        })
}

impl SubscriptionService for AutharieService {
    #[transactional(tier, feature_flag)]
    async fn list_tiers(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Vec<Tier>, CoreError> {
        DeploymentPolicy::can_view_deployments(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        let enabled = feature_flag_repository.enabled_for(organisation_id).await?;

        Ok(tier_repository
            .list()
            .await?
            .into_iter()
            .filter(|tier| tier.is_selectable() && offer_listed(tier.offer, &enabled))
            .collect())
    }

    #[transactional(tier, feature_flag, data_plane)]
    async fn list_stocked_tiers(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Vec<StockedTier>, CoreError> {
        DeploymentPolicy::can_view_deployments(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        let enabled = feature_flag_repository.enabled_for(organisation_id).await?;
        let seen_since = Utc::now() - self.placement_windows().heartbeat_window;
        let platform_builds = matches!(self.platform_builds(), PlatformBuilds::Available(_));
        let mut stocked = Vec::new();

        for tier in tier_repository.list().await? {
            if !tier.is_selectable() || !offer_listed(tier.offer, &enabled) {
                continue;
            }
            let locations = locations(
                &data_plane_repository,
                organisation_id,
                tier.offer,
                seen_since,
                platform_builds,
            )
            .await?;
            stocked.push(StockedTier {
                in_stock: in_stock(tier.offer, &locations),
                tier,
                locations,
            });
        }

        Ok(stocked)
    }

    #[transactional(deployment, subscription)]
    async fn subscription(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Subscription, CoreError> {
        DeploymentPolicy::can_view_deployments(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        let deployment = deployment_repository.get_by_id(deployment_id).await?;
        let deployment = live_deployment(deployment, organisation_id, deployment_id)?;

        Ok(subscription_repository
            .latest_for(&deployment.id)
            .await?
            .ok_or(BillingError::NoOpenSubscription {
                deployment: deployment.id.0,
            })?)
    }

    #[transactional(
        deployment,
        organisation,
        tier,
        subscription,
        billing_account,
        data_plane,
        backup_schedule,
        action,
        feature_flag
    )]
    async fn change_subscription(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        tier: TierCode,
    ) -> Result<Subscription, CoreError> {
        BillingPolicy::can_manage_billing(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity.clone(),
            organisation_id,
        )
        .await?;

        let deployment = deployment_repository.get_for_update(deployment_id).await?;
        let deployment = live_deployment(deployment, organisation_id, deployment_id)?;

        let organisation = organisation_repository
            .find_by_id(&organisation_id)
            .await?
            .ok_or(CoreError::OrganisationNotFound {
                id: organisation_id.0,
            })?;

        let now = chrono::Utc::now();
        let target = tier_repository.find(&tier).await?;
        let lifecycle = SubscriptionLifecycle::new(
            tier_repository,
            subscription_repository,
            billing_account_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        );

        let before = lifecycle.terms_of(deployment.id).await?;

        if let Some(target) = &target
            && before
                .as_ref()
                .is_none_or(|terms| terms.tier != target.code)
        {
            require_open(&feature_flag_repository, organisation_id, target.offer).await?;
        }

        let subscription = lifecycle
            .change(&identity, &organisation, &deployment, &tier, now)
            .await?;

        if before.is_some_and(|terms| terms.tier == subscription.terms().tier) {
            return Ok(subscription);
        }

        TierResize::new(
            data_plane_repository,
            deployment_repository,
            backup_schedule_repository,
            action_repository,
            self.archive_config(),
            self.deployment_domain(),
            now,
        )
        .follow(deployment, subscription.terms().offer)
        .await?;

        Ok(subscription)
    }
}

struct DetachedCatalogue;

impl PaymentCatalogue for DetachedCatalogue {
    async fn create_offer(&self, _: &CatalogueOffer) -> Result<CatalogueRefs, CoreError> {
        Err(BillingError::NotConfigured.into())
    }

    async fn update_details(
        &self,
        _: &CatalogueRefs,
        _: &str,
        _: Option<&str>,
    ) -> Result<(), CoreError> {
        Err(BillingError::NotConfigured.into())
    }

    async fn replace_price(
        &self,
        _: &CatalogueRefs,
        _: &CatalogueOffer,
    ) -> Result<ProviderPriceId, CoreError> {
        Err(BillingError::NotConfigured.into())
    }

    async fn archive_offer(&self, _: &CatalogueRefs) -> Result<(), CoreError> {
        Err(BillingError::NotConfigured.into())
    }
}

impl AutharieService {
    #[transactional(tier, fleet_audit)]
    pub async fn list_catalogue_offers(
        &self,
        identity: Identity,
    ) -> Result<Vec<OfferOverview>, CoreError> {
        OfferAdminServiceImpl::new(
            tier_repository,
            DetachedCatalogue,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .list_offers(identity)
        .await
    }

    #[transactional(tier, feature_flag, fleet_audit)]
    pub async fn list_selectable_offers(&self) -> Result<Vec<Tier>, CoreError> {
        let defaults = feature_flag_repository.defaults().await?;
        let enabled: Vec<Feature> = defaults
            .into_iter()
            .filter_map(|(feature, on)| on.then_some(feature))
            .collect();

        Ok(OfferAdminServiceImpl::new(
            tier_repository,
            DetachedCatalogue,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .list_selectable_offers()
        .await?
        .into_iter()
        .filter(|tier| offer_listed(tier.offer, &enabled))
        .collect())
    }

    #[transactional(tier, fleet_audit)]
    pub async fn create_catalogue_offer<C: PaymentCatalogue>(
        &self,
        identity: Identity,
        offer: NewOffer,
        catalogue: &C,
    ) -> Result<Tier, CoreError> {
        OfferAdminServiceImpl::new(
            tier_repository,
            catalogue,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .create_offer(identity, offer)
        .await
    }

    #[transactional(tier, fleet_audit)]
    pub async fn update_catalogue_offer<C: PaymentCatalogue>(
        &self,
        identity: Identity,
        code: TierCode,
        changes: OfferChanges,
        catalogue: &C,
    ) -> Result<Tier, CoreError> {
        OfferAdminServiceImpl::new(
            tier_repository,
            catalogue,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .update_offer(identity, code, changes)
        .await
    }

    #[transactional(tier, fleet_audit)]
    pub async fn delete_catalogue_offer<C: PaymentCatalogue>(
        &self,
        identity: Identity,
        code: TierCode,
        catalogue: &C,
    ) -> Result<(), CoreError> {
        OfferAdminServiceImpl::new(
            tier_repository,
            catalogue,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .delete_offer(identity, code)
        .await
    }

    #[transactional(billing_account)]
    pub async fn billing_account(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<BillingAccount, CoreError> {
        BillingPolicy::can_view_billing(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        Ok(billing_account_repository
            .find(&organisation_id)
            .await?
            .ok_or(BillingError::NoBillingAccount)?)
    }

    #[transactional(billing_cadence)]
    pub async fn billing_cadence(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        now: DateTime<Utc>,
    ) -> Result<BillingCadence, CoreError> {
        BillingPolicy::can_view_billing(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        billing_cadence_repository
            .in_force(&organisation_id, BillingPeriod::containing(now))
            .await
    }

    #[transactional(billing_account)]
    pub async fn save_billing_account<P: PaymentProvider>(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        details: BillingDetails,
        provider: Option<&P>,
    ) -> Result<BillingAccount, CoreError> {
        BillingPolicy::can_manage_billing(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        keep_details(
            &billing_account_repository,
            provider,
            organisation_id,
            details,
        )
        .await
    }

    #[transactional(billing_account)]
    pub async fn payment_method_session<P: PaymentProvider>(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        provider: &P,
        return_url: &str,
    ) -> Result<String, CoreError> {
        BillingPolicy::can_manage_billing(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        open_payment_method_session(
            &billing_account_repository,
            provider,
            organisation_id,
            return_url,
        )
        .await
    }

    #[transactional(statement)]
    pub async fn statements(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Vec<Statement>, CoreError> {
        BillingPolicy::can_view_billing(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        statement_repository.list_for(&organisation_id).await
    }

    #[transactional(subscription, billing_account, statement, billing_cadence)]
    pub async fn statement(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        period: BillingPeriod,
        first_period: BillingPeriod,
        now: DateTime<Utc>,
    ) -> Result<StatementView, CoreError> {
        BillingPolicy::can_view_billing(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity,
            organisation_id,
        )
        .await?;

        if period == BillingPeriod::containing(now) {
            let lines = PeriodClose::new(
                subscription_repository,
                billing_account_repository,
                statement_repository,
                billing_cadence_repository,
            )
            .estimate(organisation_id, first_period, now)
            .await?;

            Ok(StatementView::Estimate { period, lines })
        } else {
            Ok(StatementView::Stored(
                statement_repository
                    .find_by_period(&organisation_id, period)
                    .await?
                    .ok_or_else(|| BillingError::StatementNotFound {
                        period: period.to_string(),
                    })?,
            ))
        }
    }

    pub async fn deployment_features(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<SubscriptionTerms, CoreError> {
        let subscription =
            SubscriptionService::subscription(self, identity, organisation_id, deployment_id)
                .await?;

        Ok(subscription.terms().clone())
    }

    pub async fn run_billing<P: PaymentProvider>(
        &self,
        provider: &P,
        first_period: BillingPeriod,
        now: DateTime<Utc>,
    ) -> Result<BillingRun, CoreError> {
        let current = BillingPeriod::containing(now);
        let mut run = BillingRun::default();

        // Every period, not only the last one: closing is idempotent, and a
        // month that could not be closed in time is still owed.
        let ended = successors(Some(first_period), |period| Some(period.next()))
            .take_while(|period| *period < current);
        for period in ended {
            for organisation_id in self.billable_organisations(period).await? {
                match self
                    .close_period(organisation_id, period, first_period, now)
                    .await
                {
                    Ok(Some(_)) => run.closed += 1,
                    Ok(None) => {}
                    Err(error) => {
                        run.failed += 1;
                        error!(
                            organisation = %organisation_id,
                            %period,
                            %error,
                            "could not close the billing period of an organisation"
                        );
                    }
                }
            }
        }

        for statement in self.unsent_statements().await? {
            let id = statement.id();

            let mismatch = InvoiceMismatch::of(&statement);

            match self.send_statement(provider, statement, now).await {
                Ok(sent) if sent.status() == StatementStatus::Sent => {
                    run.sent += 1;
                    if let Err(error) = self.close_signal(&mismatch.dedup_key(), now).await {
                        error!(statement = %id, %error, "could not close the signal of a sent statement");
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    run.failed += 1;
                    error!(statement = %id, %error, "could not send a statement");
                    if let Some(signal) = mismatch.signal(&error, now)
                        && let Err(error) = self.write_signal(signal).await
                    {
                        error!(statement = %id, %error, "could not signal an invoice that does not match its statement");
                    }
                }
            }
        }

        for suspension in self.active_suspensions().await? {
            let organisation_id = suspension.organisation_id;

            match self.keep_suspended(organisation_id, now).await {
                Ok(stopped) => run.stopped += stopped.len(),
                Err(error) => {
                    run.failed += 1;
                    error!(
                        organisation = %organisation_id,
                        %error,
                        "could not stop the deployments of a suspended organisation"
                    );
                }
            }
        }

        Ok(run)
    }

    pub async fn apply_provider_event<P: PaymentProvider>(
        &self,
        provider: &P,
        payload: &[u8],
        signature: &str,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let event = provider.read_event(payload, signature, now)?;

        self.apply_verified_event(provider, event, now).await
    }

    #[transactional(
        provider_event,
        statement,
        billing_account,
        billing_suspension,
        subscription,
        organisation,
        deployment,
        backup_schedule,
        action
    )]
    async fn apply_verified_event<P: PaymentProvider>(
        &self,
        provider: &P,
        event: ProviderEvent,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        if !provider_event_repository.record(&event.id, now).await? {
            return Ok(());
        }

        let collection = Collection {
            statements: statement_repository,
            accounts: billing_account_repository,
            suspensions: billing_suspension_repository,
            subscriptions: subscription_repository,
            organisations: organisation_repository,
            power: DeploymentSwitch::new(
                autharie_postgres::billing::PostgresSubscriptionRepository::new(&tx),
                deployment_repository,
                backup_schedule_repository,
                action_repository,
                self.archive_config(),
                self.deployment_domain(),
                now,
            ),
        };

        match event.kind {
            ProviderEventKind::PaymentMethodReady {
                customer,
                payment_method,
            } => {
                adopt_payment_method(&collection.accounts, provider, &customer, &payment_method)
                    .await
            }
            ProviderEventKind::InvoicePaid { invoice, statement } => {
                collection.invoice_paid(&invoice, statement, now).await
            }
            ProviderEventKind::PaymentFailed { invoice, statement } => {
                collection.payment_failed(&invoice, statement, now).await
            }
            ProviderEventKind::InvoiceUncollectible { invoice, statement } => {
                collection.uncollectible(&invoice, statement, now).await
            }
            ProviderEventKind::Ignored => Ok(()),
        }
    }

    #[transactional(billing_suspension)]
    async fn active_suspensions(&self) -> Result<Vec<BillingSuspension>, CoreError> {
        billing_suspension_repository.list_active().await
    }

    #[transactional(
        statement,
        billing_account,
        billing_suspension,
        subscription,
        organisation,
        deployment,
        backup_schedule,
        action
    )]
    async fn keep_suspended(
        &self,
        organisation_id: OrganisationId,
        now: DateTime<Utc>,
    ) -> Result<Vec<DeploymentId>, CoreError> {
        Collection {
            statements: statement_repository,
            accounts: billing_account_repository,
            suspensions: billing_suspension_repository,
            subscriptions: subscription_repository,
            organisations: organisation_repository,
            power: DeploymentSwitch::new(
                autharie_postgres::billing::PostgresSubscriptionRepository::new(&tx),
                deployment_repository,
                backup_schedule_repository,
                action_repository,
                self.archive_config(),
                self.deployment_domain(),
                now,
            ),
        }
        .keep_suspended(&organisation_id, now)
        .await
    }

    #[transactional(subscription)]
    async fn billable_organisations(
        &self,
        period: BillingPeriod,
    ) -> Result<Vec<OrganisationId>, CoreError> {
        subscription_repository
            .organisations_billable_in(period)
            .await
    }

    #[transactional(subscription, billing_account, statement, billing_cadence)]
    async fn close_period(
        &self,
        organisation_id: OrganisationId,
        period: BillingPeriod,
        first_period: BillingPeriod,
        now: DateTime<Utc>,
    ) -> Result<Option<Statement>, CoreError> {
        PeriodClose::new(
            subscription_repository,
            billing_account_repository,
            statement_repository,
            billing_cadence_repository,
        )
        .close(organisation_id, period, first_period, now)
        .await
    }

    #[transactional(statement)]
    async fn unsent_statements(&self) -> Result<Vec<Statement>, CoreError> {
        statement_repository.list_unsent().await
    }

    #[transactional(billing_account, statement)]
    async fn send_statement<P: PaymentProvider>(
        &self,
        provider: &P,
        statement: Statement,
        now: DateTime<Utc>,
    ) -> Result<Statement, CoreError> {
        StatementSending::new(billing_account_repository, statement_repository, provider)
            .send_current(statement, now)
            .await
    }
}
