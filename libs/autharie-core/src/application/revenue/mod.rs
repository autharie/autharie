use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    organisation::OrganisationId,
    revenue::{
        OrganisationRevenue, Revenue, RevenueWindow, ports::RevenueService,
        service::RevenueServiceImpl,
    },
};
use autharie_macros::transactional;

use crate::{AutharieService, policy::PlatformRightsPolicy};

impl RevenueService for AutharieService {
    #[transactional(revenue)]
    async fn platform_revenue(
        &self,
        identity: Identity,
        window: RevenueWindow,
    ) -> Result<Revenue, CoreError> {
        RevenueServiceImpl::new(revenue_repository, PlatformRightsPolicy::new())
            .report(identity, window)
            .await
    }

    #[transactional(revenue)]
    async fn organisation_revenue(
        &self,
        identity: Identity,
        organisation: OrganisationId,
    ) -> Result<OrganisationRevenue, CoreError> {
        RevenueServiceImpl::new(revenue_repository, PlatformRightsPolicy::new())
            .organisation_report(identity, organisation)
            .await
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::{Identity, User};
    use sqlx::postgres::PgPoolOptions;

    use super::*;

    #[tokio::test]
    async fn reading_the_revenue_maps_a_pool_error() {
        let pool = PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(50))
            .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
            .expect("valid database url");
        let identity = Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "user".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        });

        let result = AutharieService::new(pool)
            .platform_revenue(identity, RevenueWindow::Days30)
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }
}
