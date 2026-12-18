use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use crate::{
    CoreError,
    billing::{BillingCadence, CadenceSchedule},
    organisation::{OrganisationId, value_objects::Plan},
    platform::{
        EstatePage, EstateQuery, PlatformRight, PlatformRights, Tenant, TenantPage, TenantQuery,
    },
};

/// Whether an identity may do a thing to the installation, as opposed to
/// inside an organisation.
///
/// A port rather than a test on the identity, for the reason every customer
/// right is already one: a decision taken inline in a service has no single
/// place to change when the answer stops being a boolean.
///
/// Rights come from the identity's token.
pub trait PlatformPolicy: Send + Sync {
    /// Refuses unless this identity holds that right, naming it when it
    /// refuses.
    ///
    /// A refusal that said only "insufficient permissions" would send an
    /// operator looking for a role inside an organisation, which is a
    /// different system answering a different question.
    fn require(
        &self,
        identity: Identity,
        right: PlatformRight,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Everything this identity holds.
    ///
    /// Asked when the answer is not a yes or a no.
    fn rights_of(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<PlatformRights, CoreError>> + Send;
}

/// Reading the estate.
///
/// Reads only, and it stays that way. A repository that could also write here
/// would be a way to change a tenant's deployment without going through the
/// rules that own it.
pub trait EstateRepository: Send + Sync {
    fn list_deployments(
        &self,
        query: &EstateQuery,
    ) -> impl Future<Output = Result<EstatePage, CoreError>> + Send;

    fn list_tenants(
        &self,
        query: &TenantQuery,
    ) -> impl Future<Output = Result<TenantPage, CoreError>> + Send;

    /// One organisation, with what it holds.
    ///
    /// Asked rather than found in a page: the listing is paginated, so an
    /// organisation somebody followed a link to may not be on the page the
    /// screen happens to have.
    fn find_tenant(
        &self,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<Option<Tenant>, CoreError>> + Send;
}

/// Changing what an organisation may buy.
///
/// Its own trait rather than another method on [`PlatformService`]. That one
/// is built on a repository that is read-only on purpose, and the day writing
/// a tenant becomes one of its methods is the day every screen reading the
/// estate can also write one.
pub trait TenantPlanService: Send + Sync {
    /// Moves an organisation to a plan, and with it the offers it may buy.
    ///
    /// The catalogue is not a second thing to set: which offers a plan opens
    /// is already stated by the offers themselves, in one direction, so the
    /// plan is the whole of the decision.
    fn move_tenant_to_plan(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        plan: Plan,
    ) -> impl Future<Output = Result<Tenant, CoreError>> + Send;
}

pub trait TenantBillingCadenceService: Send + Sync {
    fn tenant_billing_cadence(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<CadenceSchedule, CoreError>> + Send;

    fn set_tenant_billing_cadence(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        cadence: BillingCadence,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<CadenceSchedule, CoreError>> + Send;
}

/// What the API layer calls for the platform's own screens.
pub trait PlatformService: Send + Sync {
    fn list_estate_deployments(
        &self,
        identity: Identity,
        query: EstateQuery,
    ) -> impl Future<Output = Result<EstatePage, CoreError>> + Send;

    /// Every organisation on the installation.
    ///
    /// Which tenants exist, what they are called and what they pay for is not
    /// a fact this platform tells anybody who holds a token. Somebody asking
    /// which organisations *they* belong to is a different question, answered
    /// by a path scoped to them.
    fn list_tenants(
        &self,
        identity: Identity,
        query: TenantQuery,
    ) -> impl Future<Output = Result<TenantPage, CoreError>> + Send;

    /// One organisation on the installation.
    fn get_tenant(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<Tenant, CoreError>> + Send;

    /// What the caller holds.
    ///
    /// Needs no right of its own: asking what you may do is not a way to learn
    /// anything you may not. The console asks it to decide whether to draw the
    /// platform section at all, which it used to decide by decoding a realm
    /// role out of the token -- a rule that stopped being the one the API
    /// applies.
    fn my_platform_rights(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<PlatformRights, CoreError>> + Send;
}
