use super::http_client;
use reqwest::{Client, Response, StatusCode};

use crate::domain::{
    entities::{
        action::{AckFailure, AckOutcome, Action, ActionId},
        archive::Archive,
        dataplane::DataPlaneId,
        deployment::{Deployment, DeploymentId},
        logs::{Ending, LogLine, LogStreamRequest},
        outcome::{AgentsOutcome, DeploymentOutcomeReport, RelayedOutcome, WebhooksOutcome},
        usage::UsagePoint,
    },
    error::HeraldError,
    instance_health::InstanceHealthCheck,
    ports::{ControlPlaneRepository, HeartbeatOutcome, LogPushOutcome},
};
use crate::infrastructure::control_plane::auth::ControlPlaneAuth;

use super::dto::{
    AckActionsRequest, AckActionsResponseData, AckFailureDto, ActionDto, ClaimActionsRequest,
    DataEnvelope, DeploymentDto, HeartbeatRequest, HeartbeatResponseDto, InstanceHealthRequest,
    PushLogsRequest, PushLogsResponseDto, ReportUsageMetricsRequest,
};

/// Actions are claimed with a lease of this many seconds unless overridden
/// via [`HttpControlPlaneRepository::with_claim_settings`].
const DEFAULT_LEASE_SECONDS: u64 = 60;
/// At most this many actions are claimed per deployment per call unless
/// overridden via [`HttpControlPlaneRepository::with_claim_settings`].
const DEFAULT_CLAIM_MAX: usize = 50;

/// HTTP client implementation for communicating with the control plane API.
///
/// Authenticates with a bearer token whose subject must contain
/// `herald-service`, per the control plane's authorization rule.
pub struct HttpControlPlaneRepository {
    client: Client,
    base_url: String,
    auth: ControlPlaneAuth,
    claim_max: usize,
    claim_lease_seconds: u64,
    /// The version of the data plane chart this cluster is running.
    ///
    /// Reported with the heartbeat, because it is the only message that
    /// arrives whether or not there is any work. The control plane holds a
    /// release back from a cluster whose operator is too old for it, and a
    /// cluster that never says which version it runs is treated as too old
    /// for everything, which is safe and useless.
    operator_version: Option<String>,
    /// Where this data plane's own Gateway answers, read once at startup and
    /// sent with every heartbeat after, the same way `operator_version` is.
    gateway_address: Option<String>,
}

impl HttpControlPlaneRepository {
    /// Creates a new instance of the HTTP control plane repository, using
    /// the default claim batch size and lease duration.
    pub fn new(base_url: impl Into<String>, auth: ControlPlaneAuth) -> Self {
        Self {
            client: http_client(),
            base_url: base_url.into(),
            auth,
            claim_max: DEFAULT_CLAIM_MAX,
            claim_lease_seconds: DEFAULT_LEASE_SECONDS,
            operator_version: None,
            gateway_address: None,
        }
    }

    /// Names the version this data plane runs, to be sent with every
    /// heartbeat. Anything that is not a version is dropped here rather than
    /// sent for the control plane to reject: a chart built from a branch is
    /// tagged with the branch name, and that is not a claim about a version.
    #[must_use]
    pub fn reporting_version(mut self, version: Option<String>) -> Self {
        self.operator_version = version.filter(|value| semver::Version::parse(value).is_ok());
        self
    }

    /// Names the address this data plane's own Gateway answers on, to be
    /// sent with every heartbeat.
    #[must_use]
    pub fn reporting_gateway_address(mut self, gateway_address: Option<String>) -> Self {
        self.gateway_address = gateway_address;
        self
    }

    /// Overrides the `max`/`lease_seconds` sent with every `actions:claim`
    /// call.
    #[must_use]
    pub fn with_claim_settings(mut self, max: usize, lease_seconds: u64) -> Self {
        self.claim_max = max;
        self.claim_lease_seconds = lease_seconds;
        self
    }

    async fn ensure_success(response: Response, operation: &str) -> Result<Response, HeraldError> {
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }

        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "<unreadable body>".to_string());

        Err(HeraldError::ControlPlane {
            message: format!("{operation} failed with status {status}: {body}"),
        })
    }

    fn deployments_url(&self, dataplane_id: &DataPlaneId) -> String {
        format!("{}/dataplanes/{}/deployments", self.base_url, dataplane_id)
    }

    fn claim_url(&self, dataplane_id: &DataPlaneId) -> String {
        format!(
            "{}/dataplanes/{}/actions:claim",
            self.base_url, dataplane_id
        )
    }

    fn heartbeat_url(&self, dataplane_id: &DataPlaneId) -> String {
        format!("{}/dataplanes/{}/heartbeat", self.base_url, dataplane_id)
    }

    fn instance_health_url(&self, dataplane_id: &DataPlaneId) -> String {
        format!(
            "{}/dataplanes/{}/instance-health",
            self.base_url, dataplane_id
        )
    }

    fn outcome_url(&self, dataplane_id: &DataPlaneId, deployment_id: &uuid::Uuid) -> String {
        format!(
            "{}/dataplanes/{}/deployments/{}/outcome",
            self.base_url, dataplane_id, deployment_id
        )
    }

    fn drill_url(&self, dataplane_id: &DataPlaneId, deployment_id: &uuid::Uuid) -> String {
        format!(
            "{}/dataplanes/{}/deployments/{}/drill",
            self.base_url, dataplane_id, deployment_id
        )
    }

    fn dump_restore_url(&self, dataplane_id: &DataPlaneId, deployment_id: &uuid::Uuid) -> String {
        format!(
            "{}/dataplanes/{}/deployments/{}/dump-restore",
            self.base_url, dataplane_id, deployment_id
        )
    }

    fn archive_url(&self, dataplane_id: &DataPlaneId, deployment_id: &DeploymentId) -> String {
        format!(
            "{}/dataplanes/{}/deployments/{}/archive",
            self.base_url, dataplane_id, deployment_id
        )
    }

    /// Not nested under the data plane, unlike every other call here: the
    /// control plane scopes this one to the deployment being reported on.
    fn usage_url(&self, deployment_id: &DeploymentId) -> String {
        format!(
            "{}/deployments/{}/usage-metrics",
            self.base_url, deployment_id
        )
    }

    fn logs_url(&self, request: &LogStreamRequest) -> String {
        format!(
            "{}/dataplanes/{}/deployments/{}/logs/{}",
            self.base_url, request.dataplane_id, request.deployment_id, request.session_id
        )
    }

    fn dataplane_ack_url(&self, dataplane_id: &DataPlaneId) -> String {
        format!("{}/dataplanes/{}/actions:ack", self.base_url, dataplane_id)
    }

    async fn post_ack(
        &self,
        url: String,
        published: Vec<ActionId>,
        failed: Vec<AckFailure>,
    ) -> Result<AckOutcome, HeraldError> {
        let body = AckActionsRequest {
            published: published.into_iter().map(|id| id.0).collect(),
            failed: failed
                .iter()
                .map(|failure| AckFailureDto {
                    action_id: failure.action_id.0,
                    reason: (&failure.reason).into(),
                })
                .collect(),
        };

        let response = self
            .client
            .post(url)
            .bearer_auth(self.auth.bearer().await?)
            .json(&body)
            .send()
            .await
            .map_err(|err| HeraldError::ControlPlane {
                message: format!("failed to ack actions: {err}"),
            })?;

        let response = Self::ensure_success(response, "ack actions").await?;

        let envelope: DataEnvelope<AckActionsResponseData> =
            response
                .json()
                .await
                .map_err(|err| HeraldError::ControlPlane {
                    message: format!("failed to parse ack response: {err}"),
                })?;

        Ok(AckOutcome {
            acknowledged: envelope.data.acknowledged,
        })
    }

    fn ack_url(&self, dataplane_id: &DataPlaneId, deployment_id: &DeploymentId) -> String {
        format!(
            "{}/dataplanes/{}/deployments/{}/actions:ack",
            self.base_url, dataplane_id, deployment_id
        )
    }
}

impl ControlPlaneRepository for HttpControlPlaneRepository {
    async fn list_deployments(
        &self,
        dataplane_id: &DataPlaneId,
    ) -> Result<Vec<Deployment>, HeraldError> {
        let response = self
            .client
            .get(self.deployments_url(dataplane_id))
            .bearer_auth(self.auth.bearer().await?)
            .send()
            .await
            .map_err(|err| HeraldError::ControlPlane {
                message: format!("failed to list deployments: {err}"),
            })?;

        let response = Self::ensure_success(response, "list deployments").await?;

        let envelope: DataEnvelope<Vec<DeploymentDto>> =
            response
                .json()
                .await
                .map_err(|err| HeraldError::ControlPlane {
                    message: format!("failed to parse deployments response: {err}"),
                })?;

        Ok(envelope.data.into_iter().map(Deployment::from).collect())
    }

    async fn claim_actions(
        &self,
        dataplane_id: &DataPlaneId,
        deployment_ids: &[DeploymentId],
    ) -> Result<Vec<Action>, HeraldError> {
        let body = ClaimActionsRequest {
            deployment_ids: deployment_ids.iter().map(|id| id.0.clone()).collect(),
            max: self.claim_max,
            lease_seconds: self.claim_lease_seconds,
            include_dataplane_actions: true,
        };

        let response = self
            .client
            .post(self.claim_url(dataplane_id))
            .bearer_auth(self.auth.bearer().await?)
            .json(&body)
            .send()
            .await
            .map_err(|err| HeraldError::ControlPlane {
                message: format!("failed to claim actions: {err}"),
            })?;

        let response = Self::ensure_success(response, "claim actions").await?;

        let envelope: DataEnvelope<Vec<ActionDto>> =
            response
                .json()
                .await
                .map_err(|err| HeraldError::ControlPlane {
                    message: format!("failed to parse claim response: {err}"),
                })?;

        envelope
            .data
            .into_iter()
            .map(Action::try_from)
            .collect::<Result<Vec<_>, _>>()
    }

    async fn ack_actions(
        &self,
        dataplane_id: &DataPlaneId,
        deployment_id: &DeploymentId,
        published: Vec<ActionId>,
        failed: Vec<AckFailure>,
    ) -> Result<AckOutcome, HeraldError> {
        self.post_ack(self.ack_url(dataplane_id, deployment_id), published, failed)
            .await
    }

    async fn ack_dataplane_actions(
        &self,
        dataplane_id: &DataPlaneId,
        published: Vec<ActionId>,
        failed: Vec<AckFailure>,
    ) -> Result<AckOutcome, HeraldError> {
        self.post_ack(self.dataplane_ack_url(dataplane_id), published, failed)
            .await
    }

    async fn send_heartbeat(
        &self,
        dp_id: &DataPlaneId,
        known_certificate_fingerprint: Option<String>,
    ) -> Result<HeartbeatOutcome, HeraldError> {
        let response = self
            .client
            .post(self.heartbeat_url(dp_id))
            .bearer_auth(self.auth.bearer().await?)
            .json(&HeartbeatRequest {
                operator_version: self.operator_version.clone(),
                gateway_address: self.gateway_address.clone(),
                certificate_fingerprint: known_certificate_fingerprint,
            })
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("send_heartbeat request failed: {e}"),
            })?;

        let response = Self::ensure_success(response, "send_heartbeat").await?;

        let envelope: HeartbeatResponseDto =
            response
                .json()
                .await
                .map_err(|e| HeraldError::ControlPlane {
                    message: format!("send_heartbeat answered with something unreadable: {e}"),
                })?;

        Ok(HeartbeatOutcome {
            certificate: envelope.data.certificate.map(Into::into),
        })
    }

    async fn report_instance_health(
        &self,
        dp_id: &DataPlaneId,
        checks: &[InstanceHealthCheck],
    ) -> Result<(), HeraldError> {
        let response = self
            .client
            .post(self.instance_health_url(dp_id))
            .bearer_auth(self.auth.bearer().await?)
            .json(&InstanceHealthRequest { checks })
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_instance_health request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_instance_health").await?;

        Ok(())
    }

    async fn report_outcome(
        &self,
        dp_id: &DataPlaneId,
        report: &DeploymentOutcomeReport,
    ) -> Result<(), HeraldError> {
        let body = outcome_body(report);
        let response = self
            .client
            .post(self.outcome_url(dp_id, &report.deployment_id))
            .bearer_auth(self.auth.bearer().await?)
            .json(&body)
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_outcome request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_outcome").await?;

        Ok(())
    }

    async fn report_webhooks_outcome(
        &self,
        dp_id: &DataPlaneId,
        outcome: &WebhooksOutcome,
    ) -> Result<(), HeraldError> {
        let response = self
            .client
            .post(self.outcome_url(dp_id, &outcome.deployment_id()))
            .bearer_auth(self.auth.bearer().await?)
            .json(outcome.body())
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_webhooks_outcome request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_webhooks_outcome").await?;

        Ok(())
    }

    async fn report_agents_outcome(
        &self,
        dp_id: &DataPlaneId,
        outcome: &AgentsOutcome,
    ) -> Result<(), HeraldError> {
        let response = self
            .client
            .post(self.outcome_url(dp_id, &outcome.deployment_id()))
            .bearer_auth(self.auth.bearer().await?)
            .json(outcome.body())
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_agents_outcome request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_agents_outcome").await?;

        Ok(())
    }

    async fn report_relayed_outcome(
        &self,
        dp_id: &DataPlaneId,
        outcome: &RelayedOutcome,
    ) -> Result<(), HeraldError> {
        let response = self
            .client
            .post(self.outcome_url(dp_id, &outcome.deployment_id()))
            .bearer_auth(self.auth.bearer().await?)
            .json(outcome.body())
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_relayed_outcome request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_relayed_outcome").await?;

        Ok(())
    }

    async fn report_drill_outcome(
        &self,
        dp_id: &DataPlaneId,
        report: &DeploymentOutcomeReport,
    ) -> Result<(), HeraldError> {
        let response = self
            .client
            .post(self.drill_url(dp_id, &report.deployment_id))
            .bearer_auth(self.auth.bearer().await?)
            .json(&serde_json::json!({
                "outcome": report.outcome,
                "duration_seconds": report.duration_seconds,
                "reason": report.reason,
            }))
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_drill_outcome request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_drill_outcome").await?;

        Ok(())
    }

    async fn report_dump_restore(
        &self,
        dp_id: &DataPlaneId,
        report: &DeploymentOutcomeReport,
    ) -> Result<(), HeraldError> {
        let response = self
            .client
            .post(self.dump_restore_url(dp_id, &report.deployment_id))
            .bearer_auth(self.auth.bearer().await?)
            .json(&serde_json::json!({
                "outcome": report.outcome,
                "reason": report.reason,
                "restore_id": report.restore_id,
            }))
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_dump_restore request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_dump_restore").await?;

        Ok(())
    }

    async fn report_archive(
        &self,
        dp_id: &DataPlaneId,
        archive: &Archive,
    ) -> Result<(), HeraldError> {
        // The two outcomes of one attempt, told apart by which fields arrive.
        // A flag beside them would be a second statement of the same thing,
        // and the two could disagree.
        let body = match archive {
            Archive::Taken(taken) => serde_json::json!({
                "object_key": taken.object_key,
                // The only method a data plane carries out today. Sent rather
                // than defaulted at the other end: the control plane records
                // what the archive is, not what it assumes.
                "method": "physical",
                "postgres_major": taken.postgres_major,
                "size_bytes": taken.size_bytes,
                // What a recovery will have to ask for. Absent for an archive
                // taken before the operator reported it, which the control
                // plane records as absent rather than guessing.
                "server_name": taken.server_name,
                "started_at": taken.started_at,
                "finished_at": taken.finished_at,
            }),
            Archive::Failed(failed) => serde_json::json!({ "error": failed.reason }),
        };

        let response = self
            .client
            .post(self.archive_url(dp_id, archive.deployment_id()))
            .bearer_auth(self.auth.bearer().await?)
            .json(&body)
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_archive request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_archive").await?;

        Ok(())
    }

    async fn report_usage(
        &self,
        deployment_id: &DeploymentId,
        points: &[UsagePoint],
    ) -> Result<(), HeraldError> {
        let response = self
            .client
            .post(self.usage_url(deployment_id))
            .bearer_auth(self.auth.bearer().await?)
            .json(&ReportUsageMetricsRequest::new(points))
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("report_usage request failed: {e}"),
            })?;

        Self::ensure_success(response, "report_usage").await?;

        Ok(())
    }

    async fn push_log_lines(
        &self,
        request: &LogStreamRequest,
        lines: Vec<LogLine>,
        ending: Option<Ending>,
    ) -> Result<LogPushOutcome, HeraldError> {
        let response = self
            .client
            .post(self.logs_url(request))
            .bearer_auth(self.auth.bearer().await?)
            .json(&PushLogsRequest { lines, ending })
            .send()
            .await
            .map_err(|e| HeraldError::ControlPlane {
                message: format!("push_log_lines request failed: {e}"),
            })?;

        let status = response.status();

        // A session that never existed, or one the control plane has already
        // forgotten. Kept alongside the body check below because they are
        // different failures and only one of them has a body to read.
        if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
            return Ok(LogPushOutcome::SessionGone);
        }

        let response = Self::ensure_success(response, "push_log_lines").await?;

        // The control plane accepts a batch for a session nobody is reading
        // and discards it, so the status says nothing about whether anyone is
        // still there. The body does, and it is what lets this stop within a
        // batch instead of running to the session ceiling.
        let answer: DataEnvelope<PushLogsResponseDto> =
            response
                .json()
                .await
                .map_err(|e| HeraldError::ControlPlane {
                    message: format!("push_log_lines answered with something unreadable: {e}"),
                })?;

        Ok(if answer.data.listening {
            LogPushOutcome::Relayed
        } else {
            LogPushOutcome::SessionGone
        })
    }
}

fn outcome_body(report: &DeploymentOutcomeReport) -> serde_json::Value {
    let mut body = serde_json::json!({
        "outcome": report.outcome,
        "version": report.version,
        "reason": report.reason,
    });
    if let (Some(run_id), Some(fields)) = (report.upgrade_run_id, body.as_object_mut()) {
        fields.insert("upgrade_run_id".to_string(), serde_json::json!(run_id));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::entities::outcome::InboundOutcome;
    use httpmock::Method::{GET, POST};
    use httpmock::MockServer;
    use serde_json::json;

    fn repo(server: &MockServer) -> HttpControlPlaneRepository {
        HttpControlPlaneRepository::new(
            server.base_url(),
            ControlPlaneAuth::Static("herald-service-token".to_string()),
        )
    }

    #[tokio::test]
    async fn instance_health_is_posted_to_the_dataplane_with_one_entry_per_check() {
        let server = MockServer::start();
        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/instance-health")
                .header("authorization", "Bearer herald-service-token")
                .json_body(json!({"checks": [
                    {"deployment_id": "22222222-2222-2222-2222-222222222222", "ready": true},
                    {"deployment_id": "33333333-3333-3333-3333-333333333333", "ready": false}
                ]}));
            then.status(200).json_body(json!({"data": {"recorded": 2}}));
        });

        repo(&server)
            .report_instance_health(
                &DataPlaneId::new("dp-1"),
                &[
                    InstanceHealthCheck {
                        deployment_id: DeploymentId::new("22222222-2222-2222-2222-222222222222"),
                        ready: true,
                        wal_archiving: None,
                    },
                    InstanceHealthCheck {
                        deployment_id: DeploymentId::new("33333333-3333-3333-3333-333333333333"),
                        ready: false,
                        wal_archiving: None,
                    },
                ],
            )
            .await
            .expect("reported");

        mock.assert();
    }

    #[tokio::test]
    async fn instance_health_refused_by_an_older_control_plane_is_an_error() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/dataplanes/dp-1/instance-health");
            then.status(404);
        });

        let error = repo(&server)
            .report_instance_health(&DataPlaneId::new("dp-1"), &[])
            .await
            .expect_err("a 404 is not a success");

        assert!(
            matches!(error, HeraldError::ControlPlane { .. }),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn list_deployments_maps_response_into_domain_deployments() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("11111111-1111-1111-1111-111111111111");

        let mock = server.mock(|when, then| {
            when.method(GET)
                .path("/dataplanes/11111111-1111-1111-1111-111111111111/deployments")
                .header("authorization", "Bearer herald-service-token");
            then.status(200).json_body(json!({
                "data": [
                    {
                        "id": "22222222-2222-2222-2222-222222222222",
                        "dataplane_id": "11111111-1111-1111-1111-111111111111",
                        "organisation_id": "55555555-5555-5555-5555-555555555555",
                        "name": "my-deployment"
                    }
                ]
            }));
        });

        let deployments = repo(&server)
            .list_deployments(&dataplane_id)
            .await
            .expect("list_deployments succeeds");

        mock.assert();
        assert_eq!(deployments.len(), 1);
        assert_eq!(
            deployments[0].id,
            DeploymentId::new("22222222-2222-2222-2222-222222222222")
        );
        assert_eq!(deployments[0].name, "my-deployment");
        assert!(
            !deployments[0].log_shipping_enabled,
            "absent on the wire must mean off, not a decode failure"
        );
    }

    #[tokio::test]
    async fn a_dump_restore_outcome_is_posted_with_its_outcome_and_reason_only() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");
        let deployment_id = uuid::Uuid::from_u128(9);

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path(format!(
                    "/dataplanes/dp-1/deployments/{deployment_id}/dump-restore"
                ))
                .header("authorization", "Bearer herald-service-token")
                .json_body(json!({
                    "outcome": "dump_restore_failed",
                    "reason": "the restore job failed",
                    "restore_id": "r-1",
                }));
            then.status(204);
        });
        let succeeded = server.mock(|when, then| {
            when.method(POST)
                .path(format!(
                    "/dataplanes/dp-1/deployments/{deployment_id}/dump-restore"
                ))
                .json_body(json!({
                    "outcome": "dump_restore_succeeded",
                    "reason": null,
                    "restore_id": "r-2",
                }));
            then.status(204);
        });

        let report =
            |outcome: &str, restore_id: &str, reason: Option<&str>| DeploymentOutcomeReport {
                deployment_id,
                outcome: outcome.to_string(),
                version: None,
                duration_seconds: Some(30),
                reason: reason.map(str::to_string),
                restore_id: Some(restore_id.to_string()),
                upgrade_run_id: None,
            };

        repo(&server)
            .report_dump_restore(
                &dataplane_id,
                &report("dump_restore_failed", "r-1", Some("the restore job failed")),
            )
            .await
            .expect("posted");
        repo(&server)
            .report_dump_restore(
                &dataplane_id,
                &report("dump_restore_succeeded", "r-2", None),
            )
            .await
            .expect("posted");

        mock.assert();
        succeeded.assert();
    }

    #[tokio::test]
    async fn a_webhooks_outcome_is_posted_verbatim_to_the_outcome_endpoint() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");
        let payload = json!({
            "deployment_id": "44444444-4444-4444-4444-444444444444",
            "kind": "webhooks",
            "revision": 7,
            "webhooks": [{ "id": "w1", "phase": "Active", "secret_version": 1 }],
            "secrets": [{ "id": "w1", "version": 1, "secret": "whsec_x" }],
            "realms": ["master"],
            "requests": [],
            "unknown_future_field": true
        });
        let outcome = match InboundOutcome::parse(payload.to_string().as_bytes()) {
            Ok(InboundOutcome::Webhooks(outcome)) => outcome,
            _ => panic!("expected a webhooks outcome"),
        };

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/deployments/44444444-4444-4444-4444-444444444444/outcome")
                .header("authorization", "Bearer herald-service-token")
                .json_body(payload.clone());
            then.status(200)
                .json_body(json!({ "data": { "recorded": true } }));
        });

        repo(&server)
            .report_webhooks_outcome(&dataplane_id, &outcome)
            .await
            .expect("report_webhooks_outcome succeeds");

        mock.assert();
    }

    #[tokio::test]
    async fn an_agents_outcome_is_posted_verbatim_to_the_outcome_endpoint() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");
        let payload = json!({
            "deployment_id": "44444444-4444-4444-4444-444444444444",
            "kind": "deployment.agents",
            "revision": 7,
            "phase": "Ready",
            "gateway_client_ready": true,
            "policies": [{ "id": "p1", "phase": "Applied" }],
            "unknown_future_field": true
        });
        let outcome = match InboundOutcome::parse(payload.to_string().as_bytes()) {
            Ok(InboundOutcome::Agents(outcome)) => outcome,
            _ => panic!("expected an agents outcome"),
        };

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/deployments/44444444-4444-4444-4444-444444444444/outcome")
                .header("authorization", "Bearer herald-service-token")
                .json_body(payload.clone());
            then.status(200)
                .json_body(json!({ "data": { "recorded": true } }));
        });

        repo(&server)
            .report_agents_outcome(&dataplane_id, &outcome)
            .await
            .expect("report_agents_outcome succeeds");

        mock.assert();
    }

    #[test]
    fn the_outcome_body_carries_the_run_id_when_the_report_has_one() {
        let run = uuid::Uuid::from_u128(7);
        let mut report = DeploymentOutcomeReport::observed(
            uuid::Uuid::from_u128(1),
            "rolled_back",
            Some("26.0.0".to_string()),
        );
        report.upgrade_run_id = Some(run);

        assert_eq!(
            outcome_body(&report),
            json!({
                "outcome": "rolled_back",
                "version": "26.0.0",
                "reason": null,
                "upgrade_run_id": run.to_string(),
            })
        );
    }

    #[test]
    fn the_outcome_body_omits_the_run_id_when_the_report_has_none() {
        let report = DeploymentOutcomeReport::observed(uuid::Uuid::from_u128(1), "running", None);

        let body = outcome_body(&report);

        assert!(body.get("upgrade_run_id").is_none());
    }

    #[tokio::test]
    async fn an_outcome_sends_only_what_it_observed() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");
        let report: DeploymentOutcomeReport = serde_json::from_value(json!({
            "deployment_id": "44444444-4444-4444-4444-444444444444",
            "outcome": "running",
        }))
        .expect("a report");

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/deployments/44444444-4444-4444-4444-444444444444/outcome")
                .json_body(json!({ "outcome": "running", "version": null, "reason": null }));
            then.status(200)
                .json_body(json!({ "data": { "recorded": true } }));
        });

        repo(&server)
            .report_outcome(&dataplane_id, &report)
            .await
            .expect("reported");

        mock.assert();
    }

    #[tokio::test]
    async fn claim_actions_sends_max_and_lease_and_maps_actions() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");
        let deployment_id = DeploymentId::new("dep-1");

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/actions:claim")
                .header("authorization", "Bearer herald-service-token")
                .json_body(json!({"deployment_ids": ["dep-1"], "max": 50, "lease_seconds": 60, "include_dataplane_actions": true}));
            then.status(200).json_body(json!({
                "data": [
                    {
                        "id": "33333333-3333-3333-3333-333333333333",
                        "deployment_id": "44444444-4444-4444-4444-444444444444",
                        "dataplane_id": "11111111-1111-1111-1111-111111111111",
                        "action_type": "deployment.create",
                        "target": {"kind": "Deployment", "id": "44444444-4444-4444-4444-444444444444"},
                        "payload": {"data": {"replicas": 3}},
                        "version": 2,
                        "status": "Pending",
                        "metadata": {
                            "source": "System",
                            "created_at": "2026-01-01T00:00:00Z",
                            "constraints": {}
                        },
                        "leased_until": "2026-01-01T00:01:00Z"
                    }
                ]
            }));
        });

        let actions = repo(&server)
            .claim_actions(&dataplane_id, std::slice::from_ref(&deployment_id))
            .await
            .expect("claim_actions succeeds");

        mock.assert();
        assert_eq!(actions.len(), 1);
        let action = &actions[0];
        assert_eq!(
            action.id,
            ActionId(uuid::Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap())
        );
        assert_eq!(
            action.deployment_id,
            Some(DeploymentId::new("44444444-4444-4444-4444-444444444444"))
        );
        assert_eq!(
            action.dataplane_id,
            DataPlaneId::new("11111111-1111-1111-1111-111111111111")
        );
        assert_eq!(action.action_type, "deployment.create");
        assert_eq!(action.version, 2);
        assert_eq!(action.payload, json!({"replicas": 3}));
    }

    /// The whole point of the endpoint: every deployment this shard owns is
    /// claimed with one request, not one per deployment.
    #[tokio::test]
    async fn claim_actions_sends_every_deployment_id_in_one_request() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");
        let deployment_ids = vec![DeploymentId::new("dep-1"), DeploymentId::new("dep-2")];

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/actions:claim")
                .json_body(json!({
                    "deployment_ids": ["dep-1", "dep-2"],
                    "max": 50,
                    "lease_seconds": 60,
                    "include_dataplane_actions": true
                }));
            then.status(200).json_body(json!({"data": []}));
        });

        repo(&server)
            .claim_actions(&dataplane_id, &deployment_ids)
            .await
            .expect("claim_actions succeeds");

        mock.assert();
    }

    #[tokio::test]
    async fn ack_actions_sends_published_and_failed_and_returns_acknowledged_count() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");
        let deployment_id = DeploymentId::new("dep-1");

        let published_id =
            ActionId(uuid::Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap());
        let failed_id =
            ActionId(uuid::Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap());

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/deployments/dep-1/actions:ack")
                .header("authorization", "Bearer herald-service-token")
                .json_body(json!({
                    "published": ["11111111-1111-1111-1111-111111111111"],
                    "failed": [
                        {
                            "action_id": "22222222-2222-2222-2222-222222222222",
                            "reason": "PublishFailed"
                        }
                    ]
                }));
            then.status(200)
                .json_body(json!({"data": {"acknowledged": 2}}));
        });

        let outcome = repo(&server)
            .ack_actions(
                &dataplane_id,
                &deployment_id,
                vec![published_id],
                vec![AckFailure {
                    action_id: failed_id,
                    reason: crate::domain::entities::action::ActionFailureReason::PublishFailed,
                }],
            )
            .await
            .expect("ack_actions succeeds");

        mock.assert();
        assert_eq!(outcome.acknowledged, 2);
    }

    #[tokio::test]
    async fn ack_dataplane_actions_uses_the_dataplane_route() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");
        let published_id =
            ActionId(uuid::Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap());

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/actions:ack")
                .json_body(json!({
                    "published": ["11111111-1111-1111-1111-111111111111"],
                    "failed": []
                }));
            then.status(200)
                .json_body(json!({"data": {"acknowledged": 1}}));
        });

        let outcome = repo(&server)
            .ack_dataplane_actions(&dataplane_id, vec![published_id], vec![])
            .await
            .expect("ack_dataplane_actions succeeds");

        mock.assert();
        assert_eq!(outcome.acknowledged, 1);
    }

    /// Herald cannot find a deployment's instance without both of these, and
    /// they already travel on this response -- they were simply not being
    /// read.
    #[tokio::test]
    async fn list_deployments_reads_the_product_and_the_namespace() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");

        server.mock(|when, then| {
            when.method(GET).path("/dataplanes/dp-1/deployments");
            then.status(200).json_body(json!({
                "data": [
                    {
                        "id": "22222222-2222-2222-2222-222222222222",
                        "dataplane_id": "11111111-1111-1111-1111-111111111111",
                        "organisation_id": "55555555-5555-5555-5555-555555555555",
                        "name": "acme-prod",
                        "kind": "ferriskey",
                        "namespace": "autharie-acme-prod",
                        "log_shipping_enabled": true
                    }
                ]
            }));
        });

        let deployments = repo(&server)
            .list_deployments(&dataplane_id)
            .await
            .expect("list_deployments succeeds");

        let target = deployments[0].usage_target().expect("a usage target");
        assert_eq!(
            target.kind,
            crate::domain::entities::deployment::DeploymentKind::Ferriskey
        );
        assert_eq!(target.namespace, "autharie-acme-prod");
        assert!(deployments[0].log_shipping_enabled);
    }

    #[tokio::test]
    async fn report_usage_posts_buckets_against_the_deployment() {
        use crate::domain::entities::usage::{UsageBucket, UsageMetric, UsagePoint};
        use chrono::{DateTime, Utc};

        let server = MockServer::start();
        let deployment_id = DeploymentId::new("dep-1");
        let bucket = UsageBucket::containing(
            DateTime::parse_from_rfc3339("2026-01-01T10:05:42Z")
                .unwrap()
                .with_timezone(&Utc),
        );

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path("/deployments/dep-1/usage-metrics")
                .header("authorization", "Bearer herald-service-token")
                .json_body(json!({
                    "points": [
                        {"metric": "requests", "bucket": "2026-01-01T10:05:00Z", "value": 42},
                        {"metric": "token_events", "bucket": "2026-01-01T10:05:00Z", "value": 0}
                    ]
                }));
            then.status(200).json_body(json!({"data": {"recorded": 2}}));
        });

        repo(&server)
            .report_usage(
                &deployment_id,
                &[
                    UsagePoint {
                        metric: UsageMetric::Requests,
                        bucket,
                        value: 42,
                    },
                    UsagePoint {
                        metric: UsageMetric::TokenEvents,
                        bucket,
                        value: 0,
                    },
                ],
            )
            .await
            .expect("report_usage succeeds");

        mock.assert();
    }

    fn log_request() -> crate::domain::entities::logs::LogStreamRequest {
        use crate::domain::entities::deployment::DeploymentKind;
        use crate::domain::entities::logs::LogSessionId;

        crate::domain::entities::logs::LogStreamRequest {
            deployment_id: DeploymentId::new("dep-1"),
            dataplane_id: DataPlaneId::new("dp-1"),
            organisation_id: crate::domain::entities::logs::OrganisationId::new("org-1"),
            namespace: "autharie-acme".to_string(),
            kind: DeploymentKind::Ferriskey,
            session_id: LogSessionId(
                uuid::Uuid::parse_str("33333333-3333-3333-3333-333333333333").unwrap(),
            ),
            since_minutes: 10,
        }
    }

    #[tokio::test]
    async fn push_log_lines_posts_a_batch_against_the_session() {
        use chrono::{DateTime, Utc};

        let server = MockServer::start();

        let mock = server.mock(|when, then| {
            when.method(POST)
                .path(
                    "/dataplanes/dp-1/deployments/dep-1/logs/33333333-3333-3333-3333-333333333333",
                )
                .header("authorization", "Bearer herald-service-token")
                .json_body(json!({
                    "lines": [
                        {
                            "at": "2026-09-11T10:00:00Z",
                            "source": "ferriskey-api",
                            "message": "started"
                        }
                    ]
                }));
            then.status(200)
                .json_body(json!({"data": {"relayed": 1, "listening": true}}));
        });

        let outcome = repo(&server)
            .push_log_lines(
                &log_request(),
                vec![LogLine {
                    at: DateTime::parse_from_rfc3339("2026-09-11T10:00:00Z")
                        .unwrap()
                        .with_timezone(&Utc),
                    source: "ferriskey-api".to_string(),
                    message: "started".to_string(),
                }],
                None,
            )
            .await
            .expect("push_log_lines succeeds");

        mock.assert();
        assert_eq!(outcome, LogPushOutcome::Relayed);
    }

    /// A cluster that never says which version it runs is held back from
    /// every release that names a minimum, so this has to travel.
    #[tokio::test]
    async fn the_heartbeat_carries_the_version_this_cluster_runs() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");

        let heartbeat = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/heartbeat")
                .json_body(json!({"operator_version": "1.4.0"}));
            then.status(200)
                .json_body(json!({"data": {"recorded": true}}));
        });

        repo(&server)
            .reporting_version(Some("1.4.0".to_string()))
            .send_heartbeat(&dataplane_id, None)
            .await
            .expect("reported");

        heartbeat.assert();
    }

    /// A data plane that never learns its own Gateway's address -- one not
    /// yet assigned, or a Herald run with no Gateway configured -- must not
    /// send the field at all, so the control plane keeps whatever it last
    /// recorded rather than reading silence as "no address any more".
    #[tokio::test]
    async fn the_heartbeat_carries_the_gateway_address_when_known() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");

        let heartbeat = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/heartbeat")
                .json_body(json!({"gateway_address": "203.0.113.10"}));
            then.status(200)
                .json_body(json!({"data": {"recorded": true}}));
        });

        repo(&server)
            .reporting_gateway_address(Some("203.0.113.10".to_string()))
            .send_heartbeat(&dataplane_id, None)
            .await
            .expect("reported");

        heartbeat.assert();
    }

    /// What this cluster's own Gateway is already serving, so the control
    /// plane can skip resending a certificate this data plane already has.
    #[tokio::test]
    async fn the_heartbeat_carries_the_certificate_fingerprint_when_known() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");

        let heartbeat = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/heartbeat")
                .json_body(json!({"certificate_fingerprint": "abc123"}));
            then.status(200)
                .json_body(json!({"data": {"recorded": true}}));
        });

        repo(&server)
            .send_heartbeat(&dataplane_id, Some("abc123".to_string()))
            .await
            .expect("reported");

        heartbeat.assert();
    }

    /// The point of the round trip: a response carrying a certificate is
    /// read back into something Herald can write to its own cluster.
    #[tokio::test]
    async fn a_renewed_certificate_in_the_response_is_read_back() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");

        server.mock(|when, then| {
            when.method(POST).path("/dataplanes/dp-1/heartbeat");
            then.status(200).json_body(json!({
                "data": {
                    "recorded": true,
                    "certificate": {
                        "certificate_pem": "-----BEGIN CERTIFICATE-----\nabc\n-----END CERTIFICATE-----",
                        "private_key_pem": "-----BEGIN PRIVATE KEY-----\nxyz\n-----END PRIVATE KEY-----",
                        "fingerprint": "def456"
                    }
                }
            }));
        });

        let outcome = repo(&server)
            .send_heartbeat(&dataplane_id, None)
            .await
            .expect("reported");

        let certificate = outcome.certificate.expect("a certificate was carried");
        assert_eq!(certificate.fingerprint, "def456");
        assert!(certificate.certificate_pem.contains("BEGIN CERTIFICATE"));
        assert!(certificate.private_key_pem.contains("BEGIN PRIVATE KEY"));
    }

    /// No certificate in the response is the ordinary case -- nothing
    /// changed, or this installation distributes none at all.
    #[tokio::test]
    async fn no_certificate_in_the_response_is_read_back_as_none() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");

        server.mock(|when, then| {
            when.method(POST).path("/dataplanes/dp-1/heartbeat");
            then.status(200)
                .json_body(json!({"data": {"recorded": true}}));
        });

        let outcome = repo(&server)
            .send_heartbeat(&dataplane_id, None)
            .await
            .expect("reported");

        assert!(outcome.certificate.is_none());
    }

    /// A chart built from a branch is tagged with the branch name. Sending
    /// that would have the control plane refuse a heartbeat over something
    /// that is not a claim about a version at all.
    #[tokio::test]
    async fn a_tag_that_is_not_a_version_is_not_reported_as_one() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");

        let heartbeat = server.mock(|when, then| {
            when.method(POST)
                .path("/dataplanes/dp-1/heartbeat")
                .json_body(json!({}));
            then.status(200)
                .json_body(json!({"data": {"recorded": true}}));
        });

        repo(&server)
            .reporting_version(Some("main".to_string()))
            .send_heartbeat(&dataplane_id, None)
            .await
            .expect("reported");

        heartbeat.assert();
    }

    /// The only in-band way a reader closing the page can reach this far. It
    /// must not read as a failure, because a failure is retried.
    #[tokio::test]
    async fn a_session_the_control_plane_no_longer_knows_is_not_an_error() {
        let server = MockServer::start();

        server.mock(|when, then| {
            when.method(POST);
            then.status(404).body("no such session");
        });

        let outcome = repo(&server)
            .push_log_lines(&log_request(), Vec::new(), Some(Ending::Finished))
            .await
            .expect("a closed session is not a failure");

        assert_eq!(outcome, LogPushOutcome::SessionGone);
    }

    /// The batch was accepted, and nobody was there to receive it. The status
    /// cannot say so, because accepting and discarding is the correct thing
    /// for the control plane to do; the body is the only place it fits.
    #[tokio::test]
    async fn a_batch_nobody_received_reads_as_a_closed_session() {
        let server = MockServer::start();

        server.mock(|when, then| {
            when.method(POST);
            then.status(200)
                .json_body(json!({"data": {"relayed": 3, "listening": false}}));
        });

        let outcome = repo(&server)
            .push_log_lines(&log_request(), Vec::new(), None)
            .await
            .expect("accepted");

        assert_eq!(outcome, LogPushOutcome::SessionGone);
    }

    /// An older control plane does not send the field. Reading its silence as
    /// "nobody is reading" would stop every session after one batch.
    #[tokio::test]
    async fn a_control_plane_that_says_nothing_is_taken_as_still_listening() {
        let server = MockServer::start();

        server.mock(|when, then| {
            when.method(POST);
            then.status(200).json_body(json!({"data": {"relayed": 1}}));
        });

        let outcome = repo(&server)
            .push_log_lines(&log_request(), Vec::new(), None)
            .await
            .expect("accepted");

        assert_eq!(outcome, LogPushOutcome::Relayed);
    }

    #[tokio::test]
    async fn non_2xx_response_maps_to_control_plane_error() {
        let server = MockServer::start();
        let dataplane_id = DataPlaneId::new("dp-1");

        server.mock(|when, then| {
            when.method(GET).path("/dataplanes/dp-1/deployments");
            then.status(401).body("missing herald-service credentials");
        });

        let result = repo(&server).list_deployments(&dataplane_id).await;

        match result {
            Err(HeraldError::ControlPlane { message }) => {
                assert!(message.contains("401"));
                assert!(message.contains("missing herald-service credentials"));
            }
            other => panic!("expected ControlPlane error, got {other:?}"),
        }
    }
}
