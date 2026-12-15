use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    deployments::DeploymentId,
    organisation::OrganisationId,
    portal_images::{
        PortalImage, PortalImageBytes, PortalImageId, PortalImageKey,
        ports::{PortalImagePolicy, PortalImageService},
        service::{PortalImageServiceImpl, discard_portal_image, read_portal_image},
    },
    role::ports::PermissionProvider,
};
use autharie_macros::transactional;
use autharie_permission::Permissions;
use chrono::Utc;

use crate::{AutharieService, infrastructure::role::permissions_in, policy::PolicyContext};

struct InstanceRights<R> {
    permissions: R,
}

impl<R> PortalImagePolicy for InstanceRights<R>
where
    R: PermissionProvider,
{
    async fn can_view_images(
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

    async fn can_manage_images(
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

impl AutharieService {
    #[transactional(deployment, portal_image)]
    async fn delete_portal_image_row(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        id: PortalImageId,
    ) -> Result<PortalImageKey, CoreError> {
        PortalImageServiceImpl::new(
            deployment_repository,
            portal_image_repository,
            self.portal_images().clone(),
            InstanceRights {
                permissions: permissions_in(&tx),
            },
        )
        .delete(identity, organisation_id, deployment_id, id)
        .await
    }
}

impl PortalImageService for AutharieService {
    #[transactional(deployment, portal_image)]
    async fn list_portal_images(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Vec<PortalImage>, CoreError> {
        PortalImageServiceImpl::new(
            deployment_repository,
            portal_image_repository,
            self.portal_images().clone(),
            InstanceRights {
                permissions: permissions_in(&tx),
            },
        )
        .list(identity, organisation_id, deployment_id)
        .await
    }

    #[transactional(deployment, portal_image)]
    async fn upload_portal_image(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        bytes: Vec<u8>,
    ) -> Result<PortalImage, CoreError> {
        PortalImageServiceImpl::new(
            deployment_repository,
            portal_image_repository,
            self.portal_images().clone(),
            InstanceRights {
                permissions: permissions_in(&tx),
            },
        )
        .upload(identity, organisation_id, deployment_id, bytes, Utc::now())
        .await
    }

    async fn delete_portal_image(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        id: PortalImageId,
    ) -> Result<(), CoreError> {
        let key = self
            .delete_portal_image_row(identity, organisation_id, deployment_id, id)
            .await?;
        discard_portal_image(self.portal_images(), &key).await;

        Ok(())
    }

    async fn portal_image(&self, key: String) -> Result<PortalImageBytes, CoreError> {
        read_portal_image(self.portal_images(), &key).await
    }
}
