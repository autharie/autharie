use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    action::{
        ActionPayload, ActionSource, ActionTarget, ActionType, ActionVersion, TargetKind,
        commands::RecordActionCommand, ports::ActionService, service::ActionServiceImpl,
    },
    logs::{
        LogGroupResult, LogSearchResult, LogSession,
        commands::{PushLogLinesCommand, ReadLogsCommand, SearchLogsCommand},
        ports::{LogRelay, LogSearchIndex, LogService},
        service::{
            AcceptedLogRead, AcceptedLogSearch, LogSearchServiceImpl, LogServiceImpl,
            log_request_payload,
        },
    },
};
use autharie_macros::transactional;

use crate::{
    AutharieService,
    infrastructure::{logs::ChannelLogStream, role::permissions_in},
    policy::AuthariePolicy,
};

impl LogService for AutharieService {
    type Stream = ChannelLogStream;

    async fn read_logs(
        &self,
        identity: Identity,
        command: ReadLogsCommand,
    ) -> Result<(LogSession, ChannelLogStream), CoreError> {
        let session_id = command.session_id;

        // Registered before the data plane is told to send. The other order
        // leaves a window in which a batch arrives for a session that does
        // not exist yet, and the data plane reads that as the reader having
        // left and stops.
        let stream = self
            .log_relay()
            .open(LogSession {
                id: command.session_id,
                deployment_id: command.deployment_id,
                window: command.window,
                opened_at: chrono::Utc::now(),
            })
            .await?;

        let accepted = match self.accept_log_read(identity, command).await {
            Ok(accepted) => accepted,
            Err(refused) => {
                // Nothing was told to send, so nothing will arrive. Leaving
                // the session registered would hold a channel for the life of
                // the process.
                self.log_relay().close(session_id).await.ok();
                return Err(refused);
            }
        };

        Ok((accepted.session, stream))
    }

    /// Touches no database. The session id only ever travelled to the data
    /// plane holding the deployment, and the caller has already been checked
    /// to be a data plane agent, so there is nothing to look up and nothing
    /// to write.
    async fn push_log_lines(
        &self,
        identity: Identity,
        command: PushLogLinesCommand,
    ) -> Result<bool, CoreError> {
        // The same rule as claim, ack, heartbeat and outcome, and resolved the
        // same way: a caller able to pass this could feed a customer's screen
        // lines that never happened.
        //
        // Which data plane it is does not narrow anything further here: the
        // session id is the capability, and it only ever travelled to the
        // cluster holding that deployment.
        self.speaking_data_plane(&identity).await?;

        // An empty batch goes through the same path rather than being
        // short-circuited: it is how a data plane following a quiet instance
        // says it is still there, and the reader has to be told.
        let listening = self
            .log_relay()
            .push(command.session_id, command.lines)
            .await?;

        if let Some(end) = command.ending {
            self.log_relay().end(command.session_id, end).await?;
        }

        Ok(listening)
    }
}

impl AutharieService {
    #[transactional(deployment, audit, user, action)]
    async fn accept_log_read(
        &self,
        identity: Identity,
        command: ReadLogsCommand,
    ) -> Result<AcceptedLogRead, CoreError> {
        let accepted = LogServiceImpl::new(
            deployment_repository,
            audit_repository,
            user_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            self.log_relay().clone(),
        )
        .accept_read(identity, command)
        .await?;

        // In the same transaction as the audit entry: an action that outlived
        // a rolled-back entry would have a data plane send logs that nothing
        // recorded anyone asking for.
        ActionServiceImpl::new(action_repository)
            .record_action(RecordActionCommand::new(
                accepted.deployment.id,
                accepted.deployment.dataplane_id,
                ActionType("deployment.logs".to_string()),
                ActionTarget {
                    kind: TargetKind::Deployment,
                    id: accepted.deployment.id.0,
                },
                ActionPayload {
                    data: log_request_payload(&accepted),
                },
                ActionVersion(1),
                ActionSource::System,
            ))
            .await?;

        Ok(accepted)
    }

    /// Runs a search, gated the same way [`accept_log_read`] gates a live
    /// read: permission first, tenant ownership of any deployment filter
    /// second. `search_index` is the caller's own Quickwit adapter, held
    /// outside this crate because the control plane must not depend on
    /// herald-core for it.
    ///
    /// It is asked once the transaction is over: a search takes seconds, and
    /// would hold a database connection for as long.
    pub async fn search_logs<S>(
        &self,
        identity: Identity,
        command: SearchLogsCommand,
        search_index: S,
    ) -> Result<LogSearchResult, CoreError>
    where
        S: LogSearchIndex,
    {
        self.accept_log_search(identity, command)
            .await?
            .search(&search_index)
            .await
    }

    /// Groups by fingerprint instead of returning hits -- see
    /// [`AcceptedLogSearch::group`] for how "new" is decided.
    pub async fn group_logs<S>(
        &self,
        identity: Identity,
        command: SearchLogsCommand,
        search_index: S,
    ) -> Result<LogGroupResult, CoreError>
    where
        S: LogSearchIndex,
    {
        self.accept_log_group(identity, command)
            .await?
            .group(&search_index)
            .await
    }

    #[transactional(deployment, audit, user)]
    async fn accept_log_search(
        &self,
        identity: Identity,
        command: SearchLogsCommand,
    ) -> Result<AcceptedLogSearch, CoreError> {
        LogSearchServiceImpl::new(
            deployment_repository,
            audit_repository,
            user_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .accept_search(identity, command)
        .await
    }

    #[transactional(deployment, audit, user)]
    async fn accept_log_group(
        &self,
        identity: Identity,
        command: SearchLogsCommand,
    ) -> Result<AcceptedLogSearch, CoreError> {
        LogSearchServiceImpl::new(
            deployment_repository,
            audit_repository,
            user_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .accept_group(identity, command)
        .await
    }
}
