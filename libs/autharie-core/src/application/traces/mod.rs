use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    traces::{
        TraceDetail, TraceSearchResult,
        commands::{ReadTraceCommand, SearchTracesCommand},
        ports::TraceSearchIndex,
        service::{AcceptedTraceRead, AcceptedTraceSearch, TraceSearchServiceImpl},
    },
};
use autharie_macros::transactional;

use crate::{AutharieService, infrastructure::role::permissions_in, policy::AuthariePolicy};

impl AutharieService {
    /// Runs a trace search, gated the same way [`super::logs::search_logs`]
    /// gates a log search, and like it asks `search_index` -- the caller's own
    /// Quickwit adapter -- once the transaction is over.
    pub async fn search_traces<S>(
        &self,
        identity: Identity,
        command: SearchTracesCommand,
        search_index: S,
    ) -> Result<TraceSearchResult, CoreError>
    where
        S: TraceSearchIndex,
    {
        self.accept_trace_search(identity, command)
            .await?
            .run(&search_index)
            .await
    }

    /// Every span of one trace, for the waterfall view.
    pub async fn get_trace<S>(
        &self,
        identity: Identity,
        command: ReadTraceCommand,
        search_index: S,
    ) -> Result<TraceDetail, CoreError>
    where
        S: TraceSearchIndex,
    {
        self.accept_trace_read(identity, command)
            .await?
            .run(&search_index)
            .await
    }

    #[transactional(deployment, audit, user)]
    async fn accept_trace_search(
        &self,
        identity: Identity,
        command: SearchTracesCommand,
    ) -> Result<AcceptedTraceSearch, CoreError> {
        TraceSearchServiceImpl::new(
            deployment_repository,
            audit_repository,
            user_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .accept_search(identity, command)
        .await
    }

    #[transactional(deployment, audit, user)]
    async fn accept_trace_read(
        &self,
        identity: Identity,
        command: ReadTraceCommand,
    ) -> Result<AcceptedTraceRead, CoreError> {
        TraceSearchServiceImpl::new(
            deployment_repository,
            audit_repository,
            user_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .accept_read(identity, command)
        .await
    }
}
