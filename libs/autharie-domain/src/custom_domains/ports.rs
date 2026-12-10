use std::future::Future;

use autharie_auth::Identity;
use thiserror::Error;

use crate::{
    CoreError,
    custom_domains::{CustomDomain, CustomDomainId, CustomDomainView, DomainName},
    deployments::DeploymentId,
    organisation::OrganisationId,
};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LookupError {
    #[error("the lookup timed out")]
    Timeout,

    #[error("the lookup failed: {reason}")]
    Failed { reason: String },
}

pub trait DomainResolver: Send + Sync {
    fn txt(&self, name: &str) -> impl Future<Output = Result<Vec<String>, LookupError>> + Send;

    fn cname(&self, name: &str)
    -> impl Future<Output = Result<Option<String>, LookupError>> + Send;
}

pub trait CustomDomainRepository: Send + Sync {
    fn insert(&self, domain: &CustomDomain) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn list(
        &self,
        deployment_id: DeploymentId,
    ) -> impl Future<Output = Result<Vec<CustomDomain>, CoreError>> + Send;

    fn count_for_insert(
        &self,
        deployment_id: DeploymentId,
    ) -> impl Future<Output = Result<usize, CoreError>> + Send;

    fn name_taken(&self, name: &DomainName)
    -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn find_for_update(
        &self,
        deployment_id: DeploymentId,
        id: CustomDomainId,
    ) -> impl Future<Output = Result<Option<CustomDomain>, CoreError>> + Send;

    fn save_check(
        &self,
        domain: &CustomDomain,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn delete(
        &self,
        deployment_id: DeploymentId,
        id: CustomDomainId,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}

pub trait CustomDomainPolicy: Send + Sync {
    fn can_view_domains(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn can_manage_domains(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait CustomDomainService: Send + Sync {
    fn list_domains(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> impl Future<Output = Result<Vec<CustomDomainView>, CoreError>> + Send;

    fn add_domain(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        name: String,
    ) -> impl Future<Output = Result<CustomDomainView, CoreError>> + Send;

    fn verify_domain(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        domain_id: CustomDomainId,
    ) -> impl Future<Output = Result<CustomDomainView, CoreError>> + Send;

    fn remove_domain(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        domain_id: CustomDomainId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}
