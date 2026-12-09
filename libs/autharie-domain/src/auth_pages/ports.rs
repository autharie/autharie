use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use super::{AuthPage, PageDocument, PageSave, PageType, PageVersion};
use crate::{
    CoreError, deployments::DeploymentId, organisation::OrganisationId, themes::ThemeRealm,
};

pub trait AuthPageRepository: Send + Sync {
    fn list(
        &self,
        deployment_id: DeploymentId,
        realm: &ThemeRealm,
    ) -> impl Future<Output = Result<Vec<AuthPage>, CoreError>> + Send;

    fn create(
        &self,
        deployment_id: DeploymentId,
        realm: &ThemeRealm,
        page_type: PageType,
        document: &PageDocument,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<AuthPage>, CoreError>> + Send;

    fn replace(
        &self,
        deployment_id: DeploymentId,
        realm: &ThemeRealm,
        page_type: PageType,
        document: &PageDocument,
        expected: PageVersion,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<AuthPage>, CoreError>> + Send;

    fn delete(
        &self,
        deployment_id: DeploymentId,
        realm: &ThemeRealm,
        page_type: PageType,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}

pub trait AuthPagePolicy: Send + Sync {
    fn can_view_pages(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn can_manage_pages(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait AuthPageService: Send + Sync {
    fn list_pages(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
    ) -> impl Future<Output = Result<Vec<AuthPage>, CoreError>> + Send;

    fn put_page(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
        page_type: PageType,
        save: PageSave,
    ) -> impl Future<Output = Result<AuthPage, CoreError>> + Send;

    fn delete_page(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        realm: ThemeRealm,
        page_type: PageType,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}
