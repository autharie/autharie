use autharie_auth::Identity;
use autharie_domain::{
    billing::{BillingCadence, CadenceSchedule},
    organisation::{OrganisationId, value_objects::Plan},
    platform::{
        EstatePage, EstateQuery, PlatformRights, Tenant, TenantPage, TenantQuery,
        billing_cadence::TenantBillingCadenceServiceImpl,
        plan::TenantPlanServiceImpl,
        ports::{PlatformService, TenantBillingCadenceService, TenantPlanService},
        service::PlatformServiceImpl,
    },
};
use autharie_macros::transactional;
use chrono::{DateTime, Utc};

use crate::{AutharieService, CoreError, policy::PlatformRightsPolicy};

impl PlatformService for AutharieService {
    #[transactional(estate)]
    async fn list_estate_deployments(
        &self,
        identity: Identity,
        query: EstateQuery,
    ) -> Result<EstatePage, CoreError> {
        PlatformServiceImpl::new(estate_repository, PlatformRightsPolicy::new())
            .list_estate_deployments(identity, query)
            .await
    }

    #[transactional(estate)]
    async fn list_tenants(
        &self,
        identity: Identity,
        query: TenantQuery,
    ) -> Result<TenantPage, CoreError> {
        PlatformServiceImpl::new(estate_repository, PlatformRightsPolicy::new())
            .list_tenants(identity, query)
            .await
    }

    #[transactional(estate)]
    async fn get_tenant(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Tenant, CoreError> {
        PlatformServiceImpl::new(estate_repository, PlatformRightsPolicy::new())
            .get_tenant(identity, organisation_id)
            .await
    }

    #[transactional(estate)]
    async fn my_platform_rights(&self, identity: Identity) -> Result<PlatformRights, CoreError> {
        PlatformServiceImpl::new(estate_repository, PlatformRightsPolicy::new())
            .my_platform_rights(identity)
            .await
    }
}

impl TenantPlanService for AutharieService {
    #[transactional(estate, organisation, audit, user)]
    async fn move_tenant_to_plan(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        plan: Plan,
    ) -> Result<Tenant, CoreError> {
        TenantPlanServiceImpl::new(
            estate_repository,
            organisation_repository,
            audit_repository,
            user_repository,
            PlatformRightsPolicy::new(),
        )
        .move_tenant_to_plan(identity, organisation_id, plan)
        .await
    }
}

impl TenantBillingCadenceService for AutharieService {
    #[transactional(estate, billing_cadence, audit, user)]
    async fn tenant_billing_cadence(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        now: DateTime<Utc>,
    ) -> Result<CadenceSchedule, CoreError> {
        TenantBillingCadenceServiceImpl::new(
            estate_repository,
            billing_cadence_repository,
            audit_repository,
            user_repository,
            PlatformRightsPolicy::new(),
        )
        .tenant_billing_cadence(identity, organisation_id, now)
        .await
    }

    #[transactional(estate, billing_cadence, audit, user)]
    async fn set_tenant_billing_cadence(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        cadence: BillingCadence,
        now: DateTime<Utc>,
    ) -> Result<CadenceSchedule, CoreError> {
        TenantBillingCadenceServiceImpl::new(
            estate_repository,
            billing_cadence_repository,
            audit_repository,
            user_repository,
            PlatformRightsPolicy::new(),
        )
        .set_tenant_billing_cadence(identity, organisation_id, cadence, now)
        .await
    }
}
