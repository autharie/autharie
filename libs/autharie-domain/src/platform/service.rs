use autharie_auth::Identity;

use crate::{
    CoreError,
    organisation::OrganisationId,
    platform::{
        EstatePage, EstateQuery, PlatformRight, PlatformRights, Tenant, TenantPage, TenantQuery,
        ports::{EstateRepository, PlatformPolicy, PlatformService},
    },
};

pub struct PlatformServiceImpl<E, P>
where
    E: EstateRepository,
    P: PlatformPolicy,
{
    estate: E,
    policy: P,
}

impl<E, P> PlatformServiceImpl<E, P>
where
    E: EstateRepository,
    P: PlatformPolicy,
{
    pub fn new(estate: E, policy: P) -> Self {
        Self { estate, policy }
    }
}

impl<E, P> PlatformService for PlatformServiceImpl<E, P>
where
    E: EstateRepository,
    P: PlatformPolicy,
{
    async fn list_estate_deployments(
        &self,
        identity: Identity,
        query: EstateQuery,
    ) -> Result<EstatePage, CoreError> {
        // Before the read, not after. A refusal that first fetched the rows
        // has already done the thing it is refusing, and the rows here are
        // every tenant on the installation.
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        self.estate.list_deployments(&query).await
    }

    async fn list_tenants(
        &self,
        identity: Identity,
        query: TenantQuery,
    ) -> Result<TenantPage, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        self.estate.list_tenants(&query).await
    }

    async fn get_tenant(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Tenant, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        self.estate
            .find_tenant(organisation_id)
            .await?
            .ok_or(CoreError::OrganisationNotFound {
                id: organisation_id.0,
            })
    }

    async fn my_platform_rights(&self, identity: Identity) -> Result<PlatformRights, CoreError> {
        self.policy.rights_of(identity).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use super::*;

    #[derive(Clone, Default)]
    struct SpyEstate {
        read: Arc<AtomicBool>,
    }

    impl EstateRepository for SpyEstate {
        async fn list_deployments(&self, _query: &EstateQuery) -> Result<EstatePage, CoreError> {
            self.read.store(true, Ordering::SeqCst);

            Ok(EstatePage {
                deployments: Vec::new(),
                next_cursor: None,
            })
        }

        async fn list_tenants(&self, _query: &TenantQuery) -> Result<TenantPage, CoreError> {
            self.read.store(true, Ordering::SeqCst);

            Ok(TenantPage {
                tenants: Vec::new(),
                next_cursor: None,
            })
        }

        async fn find_tenant(
            &self,
            _organisation_id: OrganisationId,
        ) -> Result<Option<Tenant>, CoreError> {
            self.read.store(true, Ordering::SeqCst);

            Ok(None)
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

    fn caller() -> Identity {
        Identity::Client(autharie_auth::Client {
            id: "me".to_string(),
            client_id: "somebody".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    fn service(
        estate: SpyEstate,
        holding: PlatformRights,
    ) -> PlatformServiceImpl<SpyEstate, Holding> {
        PlatformServiceImpl::new(estate, Holding(holding))
    }

    /// The refusal happens before the read. Otherwise every tenant's
    /// deployments have been fetched out of the database by the time the
    /// caller is told they may not see them.
    #[tokio::test]
    async fn a_refusal_never_reaches_the_estate() {
        let estate = SpyEstate::default();
        let read = estate.read.clone();

        let refused = service(estate, PlatformRights::default())
            .list_estate_deployments(caller(), EstateQuery::new(None, None).unwrap())
            .await;

        assert!(matches!(
            refused,
            Err(CoreError::MissingPlatformRight { .. })
        ));
        assert!(
            !read.load(Ordering::SeqCst),
            "the estate was read for a caller who may not see it"
        );
    }

    #[tokio::test]
    async fn a_refusal_never_reaches_the_tenants_either() {
        let estate = SpyEstate::default();
        let read = estate.read.clone();

        let refused = service(estate, PlatformRights::default())
            .list_tenants(caller(), TenantQuery::new(None, None).unwrap())
            .await;

        assert!(matches!(
            refused,
            Err(CoreError::MissingPlatformRight { .. })
        ));
        assert!(!read.load(Ordering::SeqCst));
    }
}
