use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use crate::{
    CoreError,
    billing::TierLimits,
    deployments::DeploymentId,
    organisation::OrganisationId,
    quotas::{
        OrganisationQuotaKind, Quota, QuotaKind,
        ports::{QuotaChange, QuotaRepository},
    },
};

/// Overrides held in memory, for the tests of every service that checks one.
#[derive(Clone, Default)]
pub struct InMemoryQuotas {
    overrides: Arc<Mutex<HashMap<(OrganisationId, QuotaKind), Quota>>>,
    organisation_overrides: Arc<Mutex<HashMap<(OrganisationId, OrganisationQuotaKind), Quota>>>,
    tier_limits: Arc<Mutex<HashMap<DeploymentId, TierLimits>>>,
}

impl InMemoryQuotas {
    pub fn with(self, organisation_id: OrganisationId, kind: QuotaKind, quota: Quota) -> Self {
        self.overrides
            .lock()
            .unwrap()
            .insert((organisation_id, kind), quota);
        self
    }

    pub fn with_tier_limits(self, deployment_id: DeploymentId, limits: TierLimits) -> Self {
        self.tier_limits
            .lock()
            .unwrap()
            .insert(deployment_id, limits);
        self
    }

    pub fn with_organisation_kind(
        self,
        organisation_id: OrganisationId,
        kind: OrganisationQuotaKind,
        quota: Quota,
    ) -> Self {
        self.organisation_overrides
            .lock()
            .unwrap()
            .insert((organisation_id, kind), quota);
        self
    }
}

impl QuotaRepository for InMemoryQuotas {
    async fn overrides(
        &self,
        organisation_id: OrganisationId,
    ) -> Result<HashMap<QuotaKind, Quota>, CoreError> {
        Ok(self
            .overrides
            .lock()
            .unwrap()
            .iter()
            .filter(|((organisation, _), _)| *organisation == organisation_id)
            .map(|((_, kind), quota)| (*kind, *quota))
            .collect())
    }

    async fn deployment_tier_limits(
        &self,
        deployment_id: DeploymentId,
    ) -> Result<Option<TierLimits>, CoreError> {
        Ok(self
            .tier_limits
            .lock()
            .unwrap()
            .get(&deployment_id)
            .copied())
    }

    async fn set_override(
        &self,
        organisation_id: OrganisationId,
        kind: QuotaKind,
        quota: Option<Quota>,
        _change: &QuotaChange,
    ) -> Result<(), CoreError> {
        let mut overrides = self.overrides.lock().unwrap();
        match quota {
            Some(quota) => overrides.insert((organisation_id, kind), quota),
            None => overrides.remove(&(organisation_id, kind)),
        };
        Ok(())
    }

    async fn organisation_overrides(
        &self,
        organisation_id: OrganisationId,
    ) -> Result<HashMap<OrganisationQuotaKind, Quota>, CoreError> {
        Ok(self
            .organisation_overrides
            .lock()
            .unwrap()
            .iter()
            .filter(|((organisation, _), _)| *organisation == organisation_id)
            .map(|((_, kind), quota)| (*kind, *quota))
            .collect())
    }

    async fn set_organisation_override(
        &self,
        organisation_id: OrganisationId,
        kind: OrganisationQuotaKind,
        quota: Option<Quota>,
        _change: &QuotaChange,
    ) -> Result<(), CoreError> {
        let mut overrides = self.organisation_overrides.lock().unwrap();
        match quota {
            Some(quota) => overrides.insert((organisation_id, kind), quota),
            None => overrides.remove(&(organisation_id, kind)),
        };
        Ok(())
    }

    async fn serialise_creates(&self, _scope: uuid::Uuid, _key: &str) -> Result<(), CoreError> {
        Ok(())
    }
}
