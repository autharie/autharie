use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    custom_domains::{
        CustomDomainId, CustomDomainView,
        ports::{CustomDomainPolicy, CustomDomainService},
        service::CustomDomainServiceImpl,
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
    role::ports::PermissionProvider,
};
use autharie_macros::transactional;
use autharie_permission::Permissions;
use chrono::Utc;

use crate::{AutharieService, infrastructure::role::permissions_in, policy::PolicyContext};

struct InstanceRights<R> {
    permissions: R,
}

impl<R> CustomDomainPolicy for InstanceRights<R>
where
    R: PermissionProvider,
{
    async fn can_view_domains(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .permissions
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        PolicyContext::new(permissions).require_permission(Permissions::VIEW_INSTANCES)
    }

    async fn can_manage_domains(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .permissions
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        PolicyContext::new(permissions).require_permission(Permissions::MANAGE_INSTANCES)
    }
}

impl CustomDomainService for AutharieService {
    #[transactional(deployment, custom_domain)]
    async fn list_domains(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Vec<CustomDomainView>, CoreError> {
        CustomDomainServiceImpl::new(
            deployment_repository,
            custom_domain_repository,
            self.domain_resolver().clone(),
            InstanceRights {
                permissions: permissions_in(&tx),
            },
            self.deployment_domain(),
        )
        .list(identity, organisation_id, deployment_id)
        .await
    }

    #[transactional(deployment, custom_domain)]
    async fn add_domain(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        name: String,
    ) -> Result<CustomDomainView, CoreError> {
        CustomDomainServiceImpl::new(
            deployment_repository,
            custom_domain_repository,
            self.domain_resolver().clone(),
            InstanceRights {
                permissions: permissions_in(&tx),
            },
            self.deployment_domain(),
        )
        .add(identity, organisation_id, deployment_id, &name, Utc::now())
        .await
    }

    #[transactional(deployment, custom_domain)]
    async fn verify_domain(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        domain_id: CustomDomainId,
    ) -> Result<CustomDomainView, CoreError> {
        CustomDomainServiceImpl::new(
            deployment_repository,
            custom_domain_repository,
            self.domain_resolver().clone(),
            InstanceRights {
                permissions: permissions_in(&tx),
            },
            self.deployment_domain(),
        )
        .verify(
            identity,
            organisation_id,
            deployment_id,
            domain_id,
            Utc::now(),
        )
        .await
    }

    #[transactional(deployment, custom_domain)]
    async fn remove_domain(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        domain_id: CustomDomainId,
    ) -> Result<(), CoreError> {
        CustomDomainServiceImpl::new(
            deployment_repository,
            custom_domain_repository,
            self.domain_resolver().clone(),
            InstanceRights {
                permissions: permissions_in(&tx),
            },
            self.deployment_domain(),
        )
        .remove(identity, organisation_id, deployment_id, domain_id)
        .await
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::User;
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    use super::*;

    fn unreachable_service() -> AutharieService {
        let pool = PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(50))
            .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
            .expect("valid database url");

        AutharieService::new(pool)
    }

    fn identity() -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "user".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    #[tokio::test]
    async fn every_call_maps_a_pool_error() {
        let service = unreachable_service();
        let organisation = OrganisationId(Uuid::nil());
        let deployment = DeploymentId(Uuid::nil());
        let domain = CustomDomainId(Uuid::nil());

        assert!(matches!(
            service
                .list_domains(identity(), organisation, deployment)
                .await,
            Err(CoreError::DatabaseError { .. })
        ));
        assert!(matches!(
            service
                .add_domain(identity(), organisation, deployment, "a.example.com".into())
                .await,
            Err(CoreError::DatabaseError { .. })
        ));
        assert!(matches!(
            service
                .verify_domain(identity(), organisation, deployment, domain)
                .await,
            Err(CoreError::DatabaseError { .. })
        ));
        assert!(matches!(
            service
                .remove_domain(identity(), organisation, deployment, domain)
                .await,
            Err(CoreError::DatabaseError { .. })
        ));
    }
}
