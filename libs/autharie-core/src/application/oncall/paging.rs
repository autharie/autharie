use autharie_auth::Identity;
use autharie_domain::{
    incidents::IncidentView,
    oncall::paging::{
        PageId, PageReason, PageView, PagingPlan, PagingSteps, service::PagingServiceImpl,
    },
    signals::SignalId,
};
use autharie_persistence::SharedTx;
use autharie_postgres::{
    incidents::PostgresIncidentRepository,
    oncall::{
        PostgresOncallEventRepository, PostgresOncallPageRepository,
        PostgresOncallScheduleRepository,
    },
    signals::PostgresSignalRepository,
};
use chrono::{DateTime, Utc};

use crate::{AutharieService, CoreError, policy::PlatformRightsPolicy};

pub(crate) type Paging<'tx> = PagingServiceImpl<
    PostgresOncallPageRepository<'tx>,
    PostgresOncallScheduleRepository<'tx>,
    PostgresIncidentRepository<'tx>,
    PostgresSignalRepository<'tx>,
    PostgresOncallEventRepository<'tx>,
    PlatformRightsPolicy,
>;

pub(crate) fn paging_in<'tx>(tx: &SharedTx<'tx>) -> Paging<'tx> {
    PagingServiceImpl::new(
        PostgresOncallPageRepository::new(tx),
        PostgresOncallScheduleRepository::new(tx),
        PostgresIncidentRepository::new(tx),
        PostgresSignalRepository::new(tx),
        PostgresOncallEventRepository::new(tx),
        PlatformRightsPolicy::new(),
    )
}

pub(crate) async fn acknowledge_incident_pages(
    tx: &SharedTx<'_>,
    identity: &Identity,
    view: &IncidentView,
    now: DateTime<Utc>,
) -> Result<(), CoreError> {
    paging_in(tx)
        .acknowledge_incident(identity, view, now)
        .await
}

pub(crate) async fn acknowledge_signal_page(
    tx: &SharedTx<'_>,
    identity: &Identity,
    signal: SignalId,
    now: DateTime<Utc>,
) -> Result<(), CoreError> {
    paging_in(tx)
        .acknowledge_signal(identity, signal, now)
        .await
}

impl AutharieService {
    pub async fn acknowledge_oncall_page(
        &self,
        identity: Identity,
        id: PageId,
        now: DateTime<Utc>,
    ) -> Result<PageView, CoreError> {
        autharie_persistence::with_tx(self.pool(), autharie_postgres::map_sqlx_error, async |tx| {
            paging_in(&tx).acknowledge(identity, id, now).await
        })
        .await
    }
}

impl PagingSteps for AutharieService {
    async fn plan(&self, now: DateTime<Utc>) -> Result<PagingPlan, CoreError> {
        autharie_persistence::with_tx(self.pool(), autharie_postgres::map_sqlx_error, async |tx| {
            paging_in(&tx).plan(now).await
        })
        .await
    }

    async fn settle(&self, id: PageId, now: DateTime<Utc>) -> Result<bool, CoreError> {
        autharie_persistence::with_tx(self.pool(), autharie_postgres::map_sqlx_error, async |tx| {
            paging_in(&tx).settle(id, now).await
        })
        .await
    }

    async fn open(&self, reason: PageReason, now: DateTime<Utc>) -> Result<bool, CoreError> {
        autharie_persistence::with_tx(self.pool(), autharie_postgres::map_sqlx_error, async |tx| {
            paging_in(&tx).open(reason, now).await
        })
        .await
    }

    async fn escalate(&self, id: PageId, now: DateTime<Utc>) -> Result<bool, CoreError> {
        autharie_persistence::with_tx(self.pool(), autharie_postgres::map_sqlx_error, async |tx| {
            paging_in(&tx).escalate(id, now).await
        })
        .await
    }

    async fn announce_handover(&self, now: DateTime<Utc>) -> Result<bool, CoreError> {
        autharie_persistence::with_tx(self.pool(), autharie_postgres::map_sqlx_error, async |tx| {
            paging_in(&tx).announce_handover(now).await
        })
        .await
    }
}
