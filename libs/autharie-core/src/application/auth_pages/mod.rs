use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    auth_pages::{
        AuthPage, PageSave, PageType,
        ports::{AuthPagePolicy, AuthPageService},
        service::AuthPageServiceImpl,
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
    role::ports::PermissionProvider,
    themes::ThemeRealm,
};
use autharie_macros::transactional;
use autharie_permission::Permissions;

use crate::{AutharieService, infrastructure::role::permissions_in, policy::PolicyContext};

struct InstanceRights<R> {
    permissions: R,
}

impl<R> AuthPagePolicy for InstanceRights<R>
where
    R: PermissionProvider,
{
    async fn can_view_pages(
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

    async fn can_manage_pages(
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

impl AuthPageService for AutharieService {
    #[transactional(deployment, auth_page)]
    async fn list_pages(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
    ) -> Result<Vec<AuthPage>, CoreError> {
        AuthPageServiceImpl::new(
            deployment_repository,
            auth_page_repository,
            InstanceRights {
                permissions: permissions_in(&tx),
            },
        )
        .list_pages(identity, organisation_id, deployment_id, realm)
        .await
    }

    #[transactional(deployment, auth_page)]
    async fn put_page(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
        page_type: PageType,
        save: PageSave,
    ) -> Result<AuthPage, CoreError> {
        AuthPageServiceImpl::new(
            deployment_repository,
            auth_page_repository,
            InstanceRights {
                permissions: permissions_in(&tx),
            },
        )
        .put_page(
            identity,
            organisation_id,
            deployment_id,
            realm,
            page_type,
            save,
        )
        .await
    }

    #[transactional(deployment, auth_page)]
    async fn delete_page(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
        page_type: PageType,
    ) -> Result<(), CoreError> {
        AuthPageServiceImpl::new(
            deployment_repository,
            auth_page_repository,
            InstanceRights {
                permissions: permissions_in(&tx),
            },
        )
        .delete_page(identity, organisation_id, deployment_id, realm, page_type)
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
        let realm = || ThemeRealm::parse("master").expect("a realm");
        let save = PageSave::from_body(br#"{"document":{"va":"top","tree":[]}}"#).expect("a body");

        assert!(matches!(
            service
                .list_pages(identity(), organisation, deployment, realm())
                .await,
            Err(CoreError::DatabaseError { .. })
        ));
        assert!(matches!(
            service
                .put_page(
                    identity(),
                    organisation,
                    deployment,
                    realm(),
                    PageType::Login,
                    save
                )
                .await,
            Err(CoreError::DatabaseError { .. })
        ));
        assert!(matches!(
            service
                .delete_page(
                    identity(),
                    organisation,
                    deployment,
                    realm(),
                    PageType::Login
                )
                .await,
            Err(CoreError::DatabaseError { .. })
        ));
    }
}
