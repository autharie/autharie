use std::future::Future;

use autharie_auth::Identity;

use super::{PortalImage, PortalImageBytes, PortalImageId, PortalImageKey};
use crate::{CoreError, deployments::DeploymentId, organisation::OrganisationId};

pub trait PortalImageRepository: Send + Sync {
    fn list(
        &self,
        deployment_id: DeploymentId,
    ) -> impl Future<Output = Result<Vec<PortalImage>, CoreError>> + Send;

    fn count_for_insert(
        &self,
        deployment_id: DeploymentId,
    ) -> impl Future<Output = Result<usize, CoreError>> + Send;

    fn insert(&self, image: &PortalImage) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn delete(
        &self,
        deployment_id: DeploymentId,
        id: PortalImageId,
    ) -> impl Future<Output = Result<Option<PortalImageKey>, CoreError>> + Send;
}

pub trait PortalImageStore: Send + Sync {
    fn put(
        &self,
        key: &PortalImageKey,
        image: &PortalImageBytes,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn get(
        &self,
        key: &PortalImageKey,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, CoreError>> + Send;

    fn delete(&self, key: &PortalImageKey) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait PortalImagePolicy: Send + Sync {
    fn can_view_images(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn can_manage_images(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait PortalImageService: Send + Sync {
    fn list_portal_images(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> impl Future<Output = Result<Vec<PortalImage>, CoreError>> + Send;

    fn upload_portal_image(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        bytes: Vec<u8>,
    ) -> impl Future<Output = Result<PortalImage, CoreError>> + Send;

    fn delete_portal_image(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        id: PortalImageId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn portal_image(
        &self,
        key: String,
    ) -> impl Future<Output = Result<PortalImageBytes, CoreError>> + Send;
}
