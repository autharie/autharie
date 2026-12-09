use autharie_auth::Identity;
use chrono::Utc;

use super::{
    AuthPage, AuthPageError, PageType,
    document::PageSave,
    ports::{AuthPagePolicy, AuthPageRepository, AuthPageService},
};
use crate::{
    CoreError,
    deployments::{Deployment, DeploymentId, ports::DeploymentRepository},
    organisation::OrganisationId,
    themes::ThemeRealm,
};

pub struct AuthPageServiceImpl<D, R, P> {
    deployments: D,
    pages: R,
    policy: P,
}

impl<D, R, P> AuthPageServiceImpl<D, R, P>
where
    D: DeploymentRepository,
    R: AuthPageRepository,
    P: AuthPagePolicy,
{
    pub fn new(deployments: D, pages: R, policy: P) -> Self {
        Self {
            deployments,
            pages,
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
}

impl<D, R, P> AuthPageService for AuthPageServiceImpl<D, R, P>
where
    D: DeploymentRepository,
    R: AuthPageRepository,
    P: AuthPagePolicy,
{
    async fn list_pages(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
    ) -> Result<Vec<AuthPage>, CoreError> {
        self.policy
            .can_view_pages(identity, organisation_id)
            .await?;
        self.deployment(organisation_id, deployment_id).await?;

        let mut pages = self.pages.list(deployment_id, &realm).await?;
        pages.sort_by_key(|page| page.page_type.as_str());

        Ok(pages)
    }

    async fn put_page(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
        page_type: PageType,
        save: PageSave,
    ) -> Result<AuthPage, CoreError> {
        self.policy
            .can_manage_pages(identity, organisation_id)
            .await?;
        self.deployment(organisation_id, deployment_id).await?;

        let now = Utc::now();
        let saved = match save.version {
            None => {
                self.pages
                    .create(deployment_id, &realm, page_type, &save.document, now)
                    .await?
            }
            Some(expected) => {
                self.pages
                    .replace(
                        deployment_id,
                        &realm,
                        page_type,
                        &save.document,
                        expected,
                        now,
                    )
                    .await?
            }
        };

        saved.ok_or_else(|| AuthPageError::VersionConflict.into())
    }

    async fn delete_page(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
        page_type: PageType,
    ) -> Result<(), CoreError> {
        self.policy
            .can_manage_pages(identity, organisation_id)
            .await?;
        self.deployment(organisation_id, deployment_id).await?;
        self.pages.delete(deployment_id, &realm, page_type).await?;

        Ok(())
    }
}
