use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use super::{
    CheckOutcome, CustomDomain, CustomDomainError, CustomDomainId, CustomDomainView, DomainName,
    FALLBACK_ZONE, MAX_DOMAINS_PER_DEPLOYMENT, normalise_target,
    ports::{CustomDomainPolicy, CustomDomainRepository, DomainResolver},
};
use crate::{
    CoreError,
    deployments::{Deployment, DeploymentId, ports::DeploymentRepository},
    dns::hostname_for,
    generate_uuid_v7,
    organisation::OrganisationId,
};

pub struct CustomDomainServiceImpl<'zone, D, R, V, P> {
    deployments: D,
    domains: R,
    resolver: V,
    policy: P,
    zone: Option<&'zone str>,
}

impl<'zone, D, R, V, P> CustomDomainServiceImpl<'zone, D, R, V, P>
where
    D: DeploymentRepository,
    R: CustomDomainRepository,
    V: DomainResolver,
    P: CustomDomainPolicy,
{
    pub fn new(
        deployments: D,
        domains: R,
        resolver: V,
        policy: P,
        zone: Option<&'zone str>,
    ) -> Self {
        Self {
            deployments,
            domains,
            resolver,
            policy,
            zone,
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

    fn hostname(&self, deployment: &Deployment) -> String {
        hostname_for(&deployment.name.0, self.zone.unwrap_or(FALLBACK_ZONE))
    }

    pub async fn list(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Vec<CustomDomainView>, CoreError> {
        self.policy
            .can_view_domains(identity, organisation_id)
            .await?;
        let deployment = self.deployment(organisation_id, deployment_id).await?;
        let hostname = self.hostname(&deployment);

        Ok(self
            .domains
            .list(deployment_id)
            .await?
            .iter()
            .map(|domain| CustomDomainView::new(domain, &hostname))
            .collect())
    }

    pub async fn add(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        name: &str,
        now: DateTime<Utc>,
    ) -> Result<CustomDomainView, CoreError> {
        self.policy
            .can_manage_domains(identity, organisation_id)
            .await?;
        let deployment = self.deployment(organisation_id, deployment_id).await?;
        let name = DomainName::parse(name, self.zone)?;
        if self.zone.is_none() {
            return Err(CustomDomainError::NoZone.into());
        }
        if self.domains.name_taken(&name).await? {
            return Err(CustomDomainError::NameTaken {
                name: name.to_string(),
            }
            .into());
        }
        if self.domains.count_for_insert(deployment_id).await? >= MAX_DOMAINS_PER_DEPLOYMENT {
            return Err(CustomDomainError::DomainLimit.into());
        }

        let domain =
            CustomDomain::new(CustomDomainId(generate_uuid_v7()), deployment_id, name, now);
        self.domains.insert(&domain).await?;

        Ok(CustomDomainView::new(&domain, &self.hostname(&deployment)))
    }

    pub async fn verify(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        domain_id: CustomDomainId,
        now: DateTime<Utc>,
    ) -> Result<CustomDomainView, CoreError> {
        self.policy
            .can_manage_domains(identity, organisation_id)
            .await?;
        let deployment = self.deployment(organisation_id, deployment_id).await?;
        if self.zone.is_none() {
            return Err(CustomDomainError::NoZone.into());
        }
        let hostname = self.hostname(&deployment);

        let mut domain = self
            .domains
            .find_for_update(deployment_id, domain_id)
            .await?
            .ok_or(CustomDomainError::NotFound { id: domain_id.0 })?;
        domain.check_allowed(now)?;

        let outcome = self.check(&domain, &hostname).await;
        domain.record_check(outcome, now);
        self.domains.save_check(&domain).await?;

        Ok(CustomDomainView::new(&domain, &hostname))
    }

    pub async fn remove(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        domain_id: CustomDomainId,
    ) -> Result<(), CoreError> {
        self.policy
            .can_manage_domains(identity, organisation_id)
            .await?;
        self.deployment(organisation_id, deployment_id).await?;

        if self.domains.delete(deployment_id, domain_id).await? {
            Ok(())
        } else {
            Err(CustomDomainError::NotFound { id: domain_id.0 }.into())
        }
    }

    async fn check(&self, domain: &CustomDomain, hostname: &str) -> CheckOutcome {
        let challenge = domain.name.challenge_name();
        let Ok(texts) = self.resolver.txt(&challenge).await else {
            return CheckOutcome::Unanswered;
        };
        let Ok(target) = self.resolver.cname(domain.name.as_str()).await else {
            return CheckOutcome::Unanswered;
        };

        let expected = domain.token.expected_txt();
        if texts.is_empty() {
            return CheckOutcome::Failed("the TXT record was not found".to_string());
        }
        if !texts.contains(&expected) {
            return CheckOutcome::Failed(
                "the TXT record does not hold the expected value".to_string(),
            );
        }

        match target.map(|target| normalise_target(&target)) {
            None => CheckOutcome::Failed("the CNAME record was not found".to_string()),
            Some(target) if target != hostname.to_ascii_lowercase() => {
                CheckOutcome::Failed(format!("the CNAME points to {target}"))
            }
            Some(_) => CheckOutcome::Verified,
        }
    }
}
