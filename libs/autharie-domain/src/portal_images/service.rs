use autharie_auth::Identity;
use chrono::{DateTime, Utc};
use std::str::FromStr;

use super::{
    MAX_PORTAL_IMAGES_PER_DEPLOYMENT, PortalImage, PortalImageBytes, PortalImageError,
    PortalImageId, PortalImageKey,
    ports::{PortalImagePolicy, PortalImageRepository, PortalImageStore},
};
use crate::{
    CoreError,
    deployments::{Deployment, DeploymentId, ports::DeploymentRepository},
    generate_uuid_v7,
    organisation::OrganisationId,
};

pub async fn discard_portal_image<S: PortalImageStore>(store: &S, key: &PortalImageKey) {
    if let Err(error) = store.delete(key).await {
        tracing::warn!(%key, %error, "a portal image nothing points to stays in the store");
    }
}

pub async fn read_portal_image<S: PortalImageStore>(
    store: &S,
    key: &str,
) -> Result<PortalImageBytes, CoreError> {
    let key = PortalImageKey::from_str(key)?;
    let bytes = store.get(&key).await?.ok_or(PortalImageError::NotFound)?;

    PortalImageBytes::try_from(bytes).map_err(|error| {
        CoreError::InternalError(format!("stored portal image {key} is invalid: {error}"))
    })
}

pub struct PortalImageServiceImpl<D, R, S, P> {
    deployments: D,
    images: R,
    store: S,
    policy: P,
}

impl<D, R, S, P> PortalImageServiceImpl<D, R, S, P>
where
    D: DeploymentRepository,
    R: PortalImageRepository,
    S: PortalImageStore,
    P: PortalImagePolicy,
{
    pub fn new(deployments: D, images: R, store: S, policy: P) -> Self {
        Self {
            deployments,
            images,
            store,
            policy,
        }
    }

    async fn deployment(
        &self,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        self.deployments
            .get_by_id(deployment_id)
            .await?
            .filter(|deployment| deployment.organisation_id == organisation_id)
            .filter(|deployment| deployment.deleted_at.is_none())
            .ok_or(CoreError::DeploymentNotFound {
                id: deployment_id.0,
            })
    }

    pub async fn list(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Vec<PortalImage>, CoreError> {
        self.policy
            .can_view_images(identity, organisation_id)
            .await?;
        self.deployment(organisation_id, deployment_id).await?;

        self.images.list(deployment_id).await
    }

    pub async fn upload(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        bytes: Vec<u8>,
        now: DateTime<Utc>,
    ) -> Result<PortalImage, CoreError> {
        self.policy
            .can_manage_images(identity, organisation_id)
            .await?;
        self.deployment(organisation_id, deployment_id).await?;

        let bytes = PortalImageBytes::try_from(bytes)?;
        if self.images.count_for_insert(deployment_id).await? >= MAX_PORTAL_IMAGES_PER_DEPLOYMENT {
            return Err(PortalImageError::LimitReached {
                max: MAX_PORTAL_IMAGES_PER_DEPLOYMENT,
            }
            .into());
        }

        let image = PortalImage {
            id: PortalImageId(generate_uuid_v7()),
            deployment_id,
            key: PortalImageKey::generate(),
            format: bytes.format(),
            size_bytes: bytes.as_slice().len(),
            created_at: now,
        };

        self.store.put(&image.key, &bytes).await?;
        if let Err(error) = self.images.insert(&image).await {
            discard_portal_image(&self.store, &image.key).await;
            return Err(error);
        }

        Ok(image)
    }

    pub async fn delete(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        id: PortalImageId,
    ) -> Result<PortalImageKey, CoreError> {
        self.policy
            .can_manage_images(identity, organisation_id)
            .await?;
        self.deployment(organisation_id, deployment_id).await?;

        self.images
            .delete(deployment_id, id)
            .await?
            .ok_or_else(|| PortalImageError::NotFound.into())
    }
}
