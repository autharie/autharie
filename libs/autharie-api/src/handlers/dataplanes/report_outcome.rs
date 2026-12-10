use autharie_auth::Identity;
use autharie_core::{
    agents::{
        AgentError,
        commands::AgentsOutcome,
        ports::AgentOutcomeService,
        registry::{ReportedClient, ReportedCredential, ReportedRegistry},
        servers::{DiscoveredTool, ServerOutcome},
    },
    dataplane::{credential::SecretString, ports::DataPlaneService, value_objects::DataPlaneId},
    deployments::{DeploymentId, commands::ReportDeploymentOutcomeCommand},
    iam::{IamError, entities::IamOutcome, ports::IamOutcomeService},
    smtp::{SmtpError, commands::SmtpOutcome, ports::SmtpOutcomeService},
    themes::{ThemeError, commands::ThemeOutcome, ports::ThemeOutcomeService},
    upgrades::run::UpgradeRunId,
    webhooks::{
        RequestPhase, WebhookId,
        commands::{RequestReport, SecretReport, WebhookReport, WebhooksOutcome},
        ports::WebhookOutcomeService,
    },
};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/dataplanes/{dataplane_id}/deployments/{deployment_id}/outcome")]
pub struct ReportOutcomeRoute {
    pub dataplane_id: DataPlaneId,
    pub deployment_id: DeploymentId,
}

#[derive(Deserialize, ToSchema)]
pub struct WebhookStateReport {
    pub id: Uuid,
    pub ferriskey_id: Option<String>,
    /// `Pending`, `Active` or `Failed`.
    pub phase: String,
    pub message: Option<String>,
    #[serde(default)]
    pub secret_version: u64,
}

#[derive(Deserialize, ToSchema)]
pub struct WebhookSecretReport {
    pub id: Uuid,
    pub version: u64,
    pub secret: String,
}

#[derive(Deserialize, ToSchema)]
pub struct WebhookRequestReport {
    pub id: Uuid,
    /// `Pending`, `Done` or `Failed`.
    pub phase: String,
    pub message: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct AgentPolicyReport {
    pub id: Uuid,
    /// `Applied`, `Invalid` or `Failed`.
    pub phase: String,
    pub message: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct AgentClientReport {
    pub client_id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub source: String,
    pub kind: String,
    pub enabled: bool,
    #[serde(default)]
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Deserialize, ToSchema)]
pub struct AgentCredentialReport {
    pub request_id: Uuid,
    pub client_id: String,
    pub sealed: String,
}

#[derive(Deserialize, ToSchema)]
pub struct AgentServerToolReport {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub destructive: bool,
}

#[derive(Deserialize, ToSchema)]
pub struct AgentServerReport {
    pub id: Uuid,
    /// `Ready`, `Unreachable`, `Refused` or `Invalid`.
    pub phase: String,
    #[serde(default)]
    pub tools: Vec<AgentServerToolReport>,
    #[serde(default)]
    pub dropped: u32,
    pub message: Option<String>,
    /// When the discovery started. Absent until one has run.
    pub discovered_at: Option<DateTime<Utc>>,
    /// The `discovery_requested_at` of the server that this discovery answers.
    pub discovery_requested_at: Option<DateTime<Utc>>,
    /// The MCP protocol version the server negotiated at discovery.
    #[serde(default)]
    pub protocol_version: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct OutcomeItemReport {
    /// `Pending`, `Applied` or `Failed`.
    pub phase: String,
    pub message: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct ReportOutcomeRequest {
    /// `webhooks` for a report of a deployment's webhooks, `deployment.agents`
    /// for a report of its agents, `smtp` for a report of a realm's email
    /// provider, `portal_theme` for a report of a realm's login theme; absent
    /// for the outcome of the deployment itself.
    #[serde(default)]
    pub kind: Option<String>,

    /// The revision of the `deployment.webhooks`, `deployment.agents`,
    /// `deployment.smtp` or `deployment.portal_theme` action this report
    /// reflects. Required with every kind.
    #[serde(default)]
    pub revision: Option<u64>,

    /// Must be the deployment of the route when sent.
    #[serde(default)]
    pub deployment_id: Option<Uuid>,

    /// `Applying`, `Ready` or `Failed`. Only with `kind: deployment.agents`.
    #[serde(default)]
    pub phase: Option<String>,

    /// Whether the gateway's client exists in the realm. Only with `kind: deployment.agents`.
    #[serde(default)]
    pub gateway_client_ready: bool,

    /// Where the deployment's MCP endpoint answers. Only with `kind: deployment.agents`.
    #[serde(default)]
    pub mcp_url: Option<String>,

    /// Why the agents are not ready, when the data plane knows. Only with `kind: deployment.agents`.
    #[serde(default)]
    pub message: Option<String>,

    /// What became of each enabled policy. Only with `kind: deployment.agents`.
    #[serde(default)]
    pub policies: Vec<AgentPolicyReport>,

    #[serde(default)]
    pub clients: Vec<AgentClientReport>,

    #[serde(default)]
    pub clients_truncated: bool,

    #[serde(default)]
    pub credentials: Vec<AgentCredentialReport>,

    /// What the data plane discovered on each customer MCP server. Only with `kind: deployment.agents`.
    #[serde(default)]
    pub servers: Vec<AgentServerReport>,
    /// The realm the report is about. Only with `kind: smtp` or `kind: portal_theme`.
    #[serde(default)]
    pub realm: Option<String>,

    /// What became of the realm's email provider or login theme: exactly one
    /// item. Only with `kind: smtp` or `kind: portal_theme`.
    #[serde(default)]
    pub items: Vec<OutcomeItemReport>,

    #[serde(default)]
    pub request_id: Option<Uuid>,

    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub envelope: Option<serde_json::Value>,

    /// What the data plane observed: `running`, `failed` or `deleted`.
    /// Not sent with `kind: webhooks`, `kind: deployment.agents`, `kind: smtp` or
    /// `kind: portal_theme`.
    ///
    /// All three are things a component saw rather than inferred -- the
    /// operator wrote `Running`/`ready` or `Failed` onto the resource, and
    /// deletion is reported by whatever removed it. None of them is a timeout,
    /// which is why none needs a policy about when to give up.
    #[serde(default)]
    pub outcome: String,

    #[serde(default)]
    pub webhooks: Vec<WebhookStateReport>,

    /// Only secret versions the control plane has not been given yet.
    #[serde(default)]
    pub secrets: Vec<WebhookSecretReport>,

    #[serde(default)]
    pub realms: Vec<String>,

    #[serde(default)]
    pub requests: Vec<WebhookRequestReport>,

    /// The version the data plane sees running, when it reports one.
    ///
    /// Optional because it is new: a data plane built before this field sends
    /// nothing, and refusing its report would have it retry something that can
    /// never succeed. It is what separates an upgrade that landed from one
    /// that has not started, since an instance answers on its old version
    /// until the rollout replaces it.
    #[serde(default)]
    pub version: Option<String>,

    /// Why the data plane gave up, sent with `failed` when it knows.
    #[serde(default)]
    pub reason: Option<String>,

    /// The upgrade run a `rolled_back` outcome concerns, as the
    /// `deployment.upgrade` action carried it. Without it, or with a run that
    /// is concluded or not this deployment's, the report changes nothing.
    #[serde(default)]
    pub upgrade_run_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ReportOutcomeResponseData {
    /// `false` when the report changed nothing -- an unknown deployment, or one
    /// whose state does not accept this outcome.
    ///
    /// Not an error: reports are at-least-once, so a redelivered one is
    /// expected and must not be answered with a failure that makes a data plane
    /// retry something already recorded.
    pub recorded: bool,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ReportOutcomeResponse {
    data: ReportOutcomeResponseData,
}

fn webhooks_outcome(
    deployment_id: DeploymentId,
    request: ReportOutcomeRequest,
) -> Result<WebhooksOutcome, ApiError> {
    let bad = |error: autharie_core::webhooks::WebhookError| ApiError::BadRequest {
        reason: error.to_string(),
    };

    if request
        .deployment_id
        .is_some_and(|reported| reported != deployment_id.0)
    {
        return Err(ApiError::BadRequest {
            reason: "the report names another deployment than the route".to_string(),
        });
    }

    let revision = request.revision.ok_or_else(|| ApiError::BadRequest {
        reason: "a webhooks report needs the revision it reflects".to_string(),
    })?;

    Ok(WebhooksOutcome {
        revision,
        webhooks: request
            .webhooks
            .into_iter()
            .map(|report| {
                WebhookReport::parse(
                    report.id,
                    &report.phase,
                    report.ferriskey_id,
                    report.message,
                )
            })
            .collect::<Result<_, _>>()
            .map_err(bad)?,
        secrets: request
            .secrets
            .into_iter()
            .map(|report| SecretReport {
                id: WebhookId(report.id),
                version: report.version,
                secret: SecretString::new(report.secret),
            })
            .collect(),
        realms: request.realms,
        requests: request
            .requests
            .into_iter()
            .map(|report| {
                Ok(RequestReport {
                    id: report.id,
                    phase: RequestPhase::from_report(&report.phase)?,
                    message: report.message,
                })
            })
            .collect::<Result<_, _>>()
            .map_err(bad)?,
    })
}

fn agents_outcome(
    deployment_id: DeploymentId,
    request: ReportOutcomeRequest,
) -> Result<AgentsOutcome, ApiError> {
    if request
        .deployment_id
        .is_some_and(|reported| reported != deployment_id.0)
    {
        return Err(ApiError::BadRequest {
            reason: "the report names another deployment than the route".to_string(),
        });
    }

    let revision = request.revision.ok_or_else(|| ApiError::BadRequest {
        reason: "an agents report needs the revision it reflects".to_string(),
    })?;
    let phase = request.phase.ok_or_else(|| ApiError::BadRequest {
        reason: "an agents report needs a phase".to_string(),
    })?;

    let bad = |error: AgentError| ApiError::BadRequest {
        reason: error.to_string(),
    };

    let clients = request
        .clients
        .iter()
        .map(|report| {
            ReportedClient::parse(
                &report.client_id,
                report.name.as_deref(),
                &report.source,
                &report.kind,
                report.enabled,
                report.created_at,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(bad)?;
    let servers = request
        .servers
        .into_iter()
        .map(|report| {
            let protocol_version = report.protocol_version;
            ServerOutcome::parse(
                report.id,
                &report.phase,
                report
                    .tools
                    .into_iter()
                    .map(|tool| DiscoveredTool {
                        name: tool.name,
                        description: tool.description,
                        read_only: tool.read_only,
                        destructive: tool.destructive,
                    })
                    .collect(),
                report.dropped,
                report.message,
                report.discovered_at,
                report.discovery_requested_at,
            )
            .map(|outcome| outcome.with_protocol_version(protocol_version))
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(bad)?;
    let credentials = request
        .credentials
        .iter()
        .map(|report| {
            ReportedCredential::parse(report.request_id, &report.client_id, &report.sealed)
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(bad)?;

    let outcome = AgentsOutcome::parse(
        revision,
        &phase,
        request.gateway_client_ready,
        request.mcp_url,
        request.message,
        request
            .policies
            .into_iter()
            .map(|report| (report.id, report.phase, report.message))
            .collect(),
    )
    .map_err(bad)?;

    Ok(outcome
        .with_registry(
            ReportedRegistry {
                clients,
                truncated: request.clients_truncated,
            },
            credentials,
        )
        .with_servers(servers))
}

fn portal_theme_outcome(
    deployment_id: DeploymentId,
    request: ReportOutcomeRequest,
) -> Result<ThemeOutcome, ApiError> {
    if request
        .deployment_id
        .is_some_and(|reported| reported != deployment_id.0)
    {
        return Err(ApiError::BadRequest {
            reason: "the report names another deployment than the route".to_string(),
        });
    }

    let revision = request.revision.ok_or_else(|| ApiError::BadRequest {
        reason: "a portal_theme report needs the revision it reflects".to_string(),
    })?;
    let realm = request.realm.ok_or_else(|| ApiError::BadRequest {
        reason: "a portal_theme report needs the realm it is about".to_string(),
    })?;

    ThemeOutcome::parse(
        revision,
        &realm,
        request
            .items
            .into_iter()
            .map(|item| (item.phase, item.message))
            .collect(),
    )
    .map_err(|error: ThemeError| ApiError::BadRequest {
        reason: error.to_string(),
    })
}

fn smtp_outcome(
    deployment_id: DeploymentId,
    request: ReportOutcomeRequest,
) -> Result<SmtpOutcome, ApiError> {
    if request
        .deployment_id
        .is_some_and(|reported| reported != deployment_id.0)
    {
        return Err(ApiError::BadRequest {
            reason: "the report names another deployment than the route".to_string(),
        });
    }

    let revision = request.revision.ok_or_else(|| ApiError::BadRequest {
        reason: "an smtp report needs the revision it reflects".to_string(),
    })?;
    let realm = request.realm.ok_or_else(|| ApiError::BadRequest {
        reason: "an smtp report needs the realm it is about".to_string(),
    })?;

    SmtpOutcome::parse(
        revision,
        &realm,
        request
            .items
            .into_iter()
            .map(|item| (item.phase, item.message))
            .collect(),
    )
    .map_err(|error: SmtpError| ApiError::BadRequest {
        reason: error.to_string(),
    })
}

fn iam_outcome(
    deployment_id: DeploymentId,
    request: ReportOutcomeRequest,
) -> Result<IamOutcome, ApiError> {
    if request
        .deployment_id
        .is_some_and(|reported| reported != deployment_id.0)
    {
        return Err(ApiError::BadRequest {
            reason: "the report names another deployment than the route".to_string(),
        });
    }

    IamOutcome::parse(
        request.request_id,
        request.phase.as_deref(),
        request.message,
        request.envelope,
    )
    .map_err(|error: IamError| ApiError::BadRequest {
        reason: error.to_string(),
    })
}

fn deployment_outcome_command(
    dataplane_id: DataPlaneId,
    deployment_id: DeploymentId,
    request: &ReportOutcomeRequest,
) -> Result<ReportDeploymentOutcomeCommand, ApiError> {
    Ok(ReportDeploymentOutcomeCommand::parse(
        dataplane_id,
        deployment_id,
        request.outcome.as_str(),
        request.version.as_deref(),
    )
    .map_err(|reason| ApiError::BadRequest { reason })?
    .with_reason(request.reason.as_deref())
    .with_upgrade_run(request.upgrade_run_id.map(UpgradeRunId)))
}

#[utoipa::path(
    post,
    path = "/{dataplane_id}/deployments/{deployment_id}/outcome",
    summary = "report what a data plane did with a deployment",
    tag = "dataplanes",
    description = "Records an outcome the data plane observed directly. This is the only \
                   path by which the control plane learns what happened to a deployment \
                   after it was handed over. With `kind: webhooks` it records the state of \
                   the deployment's webhooks, new signing secrets, its realms and the result \
                   of rotation and retry requests instead; with `kind: deployment.agents` it \
                   records the status of the deployment's agents and the phase of each policy; \
                   with `kind: smtp` it records the state of one realm's email provider; \
                   with `kind: portal_theme` it records the state of one realm's login theme; \
                   with `kind: iam` it records the answer to one IAM request: `request_id`, \
                   `phase` (`Done` with the sealed `envelope`, or `Failed` with a `message`); \
                   an answer to a request already answered is ignored. \
                   A report older than the one already applied changes nothing.",
    params(ReportOutcomeRoute),
    request_body = ReportOutcomeRequest,
    responses(
        (status = 200, description = "Outcome recorded", body = ReportOutcomeResponse),
        (status = 400, description = "Unknown outcome", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "Caller is not herald", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(
        ("bearer_auth" = [])
    )
)]
pub async fn report_outcome_handler(
    ReportOutcomeRoute {
        dataplane_id,
        deployment_id,
    }: ReportOutcomeRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<ReportOutcomeRequest>,
) -> Result<Response<ReportOutcomeResponse>, ApiError> {
    let recorded = match request.kind.as_deref() {
        None => {
            let command = deployment_outcome_command(dataplane_id, deployment_id, &request)?;

            state.service.report_outcome(identity, command).await?
        }
        Some("webhooks") => {
            let outcome = webhooks_outcome(deployment_id, request)?;

            state
                .service
                .report_webhooks_outcome(identity, deployment_id, outcome)
                .await?
        }
        Some("deployment.agents") => {
            let outcome = agents_outcome(deployment_id, request)?;

            state
                .service
                .report_agents_outcome(identity, deployment_id, outcome)
                .await?
        }
        Some("smtp") => {
            let outcome = smtp_outcome(deployment_id, request)?;

            state
                .service
                .report_smtp_outcome(identity, deployment_id, outcome)
                .await?
        }
        Some("iam") => {
            let outcome = iam_outcome(deployment_id, request)?;

            state
                .service
                .report_iam_outcome(identity, deployment_id, outcome)
                .await?
        }
        Some("portal_theme") => {
            let outcome = portal_theme_outcome(deployment_id, request)?;

            state
                .service
                .report_theme_outcome(identity, deployment_id, outcome)
                .await?
        }
        Some(other) => {
            return Err(ApiError::BadRequest {
                reason: format!("'{other}' is not a kind of outcome"),
            });
        }
    };

    Ok(Response::OK(ReportOutcomeResponse {
        data: ReportOutcomeResponseData { recorded },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An outcome the control plane does not know is a caller mistake, not a
    /// deployment that failed. Rejecting it stops a typo being recorded as
    /// something that happened.
    #[test]
    fn an_unknown_outcome_is_rejected() {
        let result = ReportDeploymentOutcomeCommand::parse(
            DataPlaneId(uuid::Uuid::new_v4()),
            DeploymentId(uuid::Uuid::new_v4()),
            "exploded",
            None,
        );

        assert!(result.is_err());
    }

    #[test]
    fn a_rolled_back_report_with_a_run_parses_into_the_command() {
        let run = Uuid::new_v4();
        let body = request(serde_json::json!({
            "outcome": "rolled_back",
            "version": "26.0.0",
            "reason": "never became ready",
            "upgrade_run_id": run,
        }));

        let command = deployment_outcome_command(
            DataPlaneId(Uuid::new_v4()),
            DeploymentId(Uuid::new_v4()),
            &body,
        )
        .expect("a known outcome");

        assert_eq!(
            command.outcome,
            autharie_core::deployments::commands::DeploymentOutcome::RolledBack
        );
        assert_eq!(command.upgrade_run_id, Some(UpgradeRunId(run)));
        assert_eq!(command.reason.as_deref(), Some("never became ready"));
    }

    #[test]
    fn an_unknown_outcome_in_a_request_is_still_a_bad_request() {
        let body = request(serde_json::json!({ "outcome": "undone" }));

        let refused = deployment_outcome_command(
            DataPlaneId(Uuid::new_v4()),
            DeploymentId(Uuid::new_v4()),
            &body,
        );

        assert!(matches!(refused, Err(ApiError::BadRequest { .. })));
    }

    fn request(body: serde_json::Value) -> ReportOutcomeRequest {
        serde_json::from_value(body).expect("a request")
    }

    #[test]
    fn a_report_without_a_kind_is_the_deployments_own_outcome() {
        let body = request(serde_json::json!({ "outcome": "running", "version": "26.0.1" }));

        assert!(body.kind.is_none());
        assert_eq!(body.outcome, "running");
    }

    #[test]
    fn an_agents_report_carries_the_registry_and_the_sealed_credentials() {
        let deployment = DeploymentId(Uuid::new_v4());
        let waiting = Uuid::new_v4();
        let outcome = agents_outcome(
            deployment,
            request(serde_json::json!({
                "deployment_id": deployment.0,
                "kind": "deployment.agents",
                "revision": 2,
                "phase": "Ready",
                "clients": [
                    { "client_id": "dcr", "source": "dynamic", "kind": "delegated", "enabled": true },
                    { "client_id": "agent-a-abc123", "name": "A", "source": "autharie",
                      "kind": "autonomous", "enabled": false, "created_at": "2026-10-23T10:00:00Z" }
                ],
                "clients_truncated": true,
                "credentials": [
                    { "request_id": waiting, "client_id": "agent-a-abc123", "sealed": "c2VhbGVk" }
                ]
            })),
        )
        .expect("accepted");

        assert_eq!(outcome.registry.clients.len(), 2);
        assert!(outcome.registry.truncated);
        assert_eq!(outcome.credentials[0].request_id, waiting);
    }

    #[test]
    fn an_agents_report_without_clients_is_an_empty_registry() {
        let deployment = DeploymentId(Uuid::new_v4());
        let outcome = agents_outcome(
            deployment,
            request(serde_json::json!({
                "kind": "deployment.agents", "revision": 1, "phase": "Ready"
            })),
        )
        .expect("accepted");

        assert!(outcome.registry.clients.is_empty());
        assert!(!outcome.registry.truncated);
        assert!(outcome.credentials.is_empty());
    }

    #[test]
    fn an_agents_report_with_an_unknown_source_or_a_malformed_secret_is_a_400() {
        let deployment = DeploymentId(Uuid::new_v4());

        for body in [
            serde_json::json!({ "kind": "deployment.agents", "revision": 1, "phase": "Ready",
                "clients": [{ "client_id": "x", "source": "admin", "kind": "delegated", "enabled": true }] }),
            serde_json::json!({ "kind": "deployment.agents", "revision": 1, "phase": "Ready",
                "clients": [{ "client_id": "x", "source": "seen", "kind": "delegated", "enabled": true }] }),
            serde_json::json!({ "kind": "deployment.agents", "revision": 1, "phase": "Ready",
                "credentials": [{ "request_id": Uuid::new_v4(), "client_id": "x", "sealed": "not base64 !" }] }),
        ] {
            assert!(matches!(
                agents_outcome(deployment, request(body)),
                Err(ApiError::BadRequest { .. })
            ));
        }
    }

    #[test]
    fn a_webhooks_report_is_read_with_its_secrets_and_requests() {
        let deployment = DeploymentId(Uuid::new_v4());
        let webhook = Uuid::new_v4();
        let outcome = webhooks_outcome(
            deployment,
            request(serde_json::json!({
                "deployment_id": deployment.0,
                "kind": "webhooks",
                "revision": 4,
                "webhooks": [{
                    "id": webhook, "ferriskey_id": "fk", "phase": "Active", "secret_version": 1
                }],
                "secrets": [{ "id": webhook, "version": 1, "secret": "whsec" }],
                "realms": ["master"],
                "requests": [{ "id": Uuid::new_v4(), "phase": "Done" }]
            })),
        )
        .expect("accepted");

        assert_eq!(outcome.revision, 4);
        assert_eq!(outcome.webhooks.len(), 1);
        assert_eq!(outcome.secrets[0].version, 1);
        assert_eq!(outcome.realms, vec!["master".to_string()]);
        assert_eq!(outcome.requests[0].phase, RequestPhase::Done);
    }

    #[test]
    fn a_webhooks_report_needs_a_revision_a_known_phase_and_its_own_deployment() {
        let deployment = DeploymentId(Uuid::new_v4());

        for body in [
            serde_json::json!({ "kind": "webhooks" }),
            serde_json::json!({ "kind": "webhooks", "revision": 1,
                "webhooks": [{ "id": Uuid::new_v4(), "phase": "Exploded" }] }),
            serde_json::json!({ "kind": "webhooks", "revision": 1,
                "requests": [{ "id": Uuid::new_v4(), "phase": "Exploded" }] }),
            serde_json::json!({ "kind": "webhooks", "revision": 1,
                "deployment_id": Uuid::new_v4() }),
        ] {
            assert!(matches!(
                webhooks_outcome(deployment, request(body)),
                Err(ApiError::BadRequest { .. })
            ),);
        }
    }

    #[test]
    fn an_smtp_report_is_read_as_the_data_plane_sends_it() {
        let deployment = DeploymentId(Uuid::new_v4());

        let outcome = smtp_outcome(
            deployment,
            request(serde_json::json!({
                "deployment_id": deployment.0,
                "kind": "smtp",
                "revision": 4,
                "realm": "customers",
                "items": [{ "phase": "Failed", "message": "535 refused" }]
            })),
        )
        .expect("accepted");

        assert_eq!(outcome.revision, 4);
        assert_eq!(outcome.realm.as_str(), "customers");
        assert_eq!(
            outcome.state,
            autharie_core::smtp::SmtpState::Failed {
                message: "535 refused".to_string()
            }
        );
    }

    #[test]
    fn an_smtp_report_needs_a_revision_a_realm_one_known_item_and_its_own_deployment() {
        let deployment = DeploymentId(Uuid::new_v4());
        let item = serde_json::json!([{ "phase": "Applied" }]);

        for body in [
            serde_json::json!({ "kind": "smtp", "realm": "master", "items": item }),
            serde_json::json!({ "kind": "smtp", "revision": 1, "items": item }),
            serde_json::json!({ "kind": "smtp", "revision": 1, "realm": "master" }),
            serde_json::json!({ "kind": "smtp", "revision": 1, "realm": "master",
                "items": [{ "phase": "Applied" }, { "phase": "Applied" }] }),
            serde_json::json!({ "kind": "smtp", "revision": 1, "realm": "master",
                "items": [{ "phase": "Exploded" }] }),
            serde_json::json!({ "kind": "smtp", "revision": 1, "realm": "bad realm", "items": item }),
            serde_json::json!({ "kind": "smtp", "revision": 1, "realm": "master", "items": item,
                "deployment_id": Uuid::new_v4() }),
        ] {
            assert!(matches!(
                smtp_outcome(deployment, request(body)),
                Err(ApiError::BadRequest { .. })
            ));
        }
    }

    #[test]
    fn a_portal_theme_report_is_read_as_the_data_plane_sends_it() {
        let deployment = DeploymentId(Uuid::new_v4());

        let outcome = portal_theme_outcome(
            deployment,
            request(serde_json::json!({
                "deployment_id": deployment.0,
                "kind": "portal_theme",
                "revision": 4,
                "realm": "customers",
                "items": [{ "phase": "Failed", "message": "404 portal themes" }]
            })),
        )
        .expect("accepted");

        assert_eq!(outcome.revision, 4);
        assert_eq!(outcome.realm.as_str(), "customers");
        assert_eq!(
            outcome.state,
            autharie_core::themes::ThemeState::Failed {
                message: "404 portal themes".to_string()
            }
        );
    }

    #[test]
    fn a_portal_theme_report_needs_a_revision_a_realm_one_known_item_and_its_own_deployment() {
        let deployment = DeploymentId(Uuid::new_v4());
        let item = serde_json::json!([{ "phase": "Applied" }]);

        for body in [
            serde_json::json!({ "kind": "portal_theme", "realm": "master", "items": item }),
            serde_json::json!({ "kind": "portal_theme", "revision": 1, "items": item }),
            serde_json::json!({ "kind": "portal_theme", "revision": 1, "realm": "master" }),
            serde_json::json!({ "kind": "portal_theme", "revision": 1, "realm": "master",
                "items": [{ "phase": "Applied" }, { "phase": "Applied" }] }),
            serde_json::json!({ "kind": "portal_theme", "revision": 1, "realm": "master",
                "items": [{ "phase": "Exploded" }] }),
            serde_json::json!({ "kind": "portal_theme", "revision": 1, "realm": "bad realm",
                "items": item }),
            serde_json::json!({ "kind": "portal_theme", "revision": 1, "realm": "master",
                "items": item, "deployment_id": Uuid::new_v4() }),
        ] {
            assert!(matches!(
                portal_theme_outcome(deployment, request(body)),
                Err(ApiError::BadRequest { .. })
            ));
        }
    }

    fn envelope() -> serde_json::Value {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

        serde_json::json!({
            "v": 1,
            "alg": "RSA-OAEP-256+A256GCM",
            "ek": URL_SAFE_NO_PAD.encode([1u8; 256]),
            "iv": URL_SAFE_NO_PAD.encode([2u8; 12]),
            "ct": URL_SAFE_NO_PAD.encode([3u8; 40]),
        })
    }

    #[test]
    fn an_iam_report_is_read_as_the_data_plane_sends_it() {
        let deployment = DeploymentId(Uuid::new_v4());
        let asked = Uuid::new_v4();

        let done = iam_outcome(
            deployment,
            request(serde_json::json!({
                "deployment_id": deployment.0,
                "kind": "iam",
                "request_id": asked,
                "phase": "Done",
                "envelope": envelope()
            })),
        )
        .expect("accepted");
        let failed = iam_outcome(
            deployment,
            request(serde_json::json!({
                "kind": "iam", "request_id": asked, "phase": "Failed", "message": "too large"
            })),
        )
        .expect("accepted");

        assert_eq!(done.request_id, asked);
        assert!(matches!(
            done.verdict,
            autharie_core::iam::IamVerdict::Done(_)
        ));
        assert_eq!(
            failed.verdict,
            autharie_core::iam::IamVerdict::Failed {
                message: "too large".to_string()
            }
        );
    }

    #[test]
    fn an_iam_report_needs_an_id_a_known_phase_a_valid_envelope_and_its_own_deployment() {
        let deployment = DeploymentId(Uuid::new_v4());
        let asked = Uuid::new_v4();

        for body in [
            serde_json::json!({ "kind": "iam", "phase": "Failed" }),
            serde_json::json!({ "kind": "iam", "request_id": asked }),
            serde_json::json!({ "kind": "iam", "request_id": asked, "phase": "Pending" }),
            serde_json::json!({ "kind": "iam", "request_id": asked, "phase": "Done" }),
            serde_json::json!({ "kind": "iam", "request_id": asked, "phase": "Done",
                "envelope": { "ct": "clear" } }),
            serde_json::json!({ "kind": "iam", "request_id": asked, "phase": "Done",
                "envelope": "not an object" }),
            serde_json::json!({ "kind": "iam", "request_id": asked, "phase": "Failed",
                "deployment_id": Uuid::new_v4() }),
        ] {
            assert!(matches!(
                iam_outcome(deployment, request(body)),
                Err(ApiError::BadRequest { .. })
            ));
        }
    }

    #[test]
    fn every_outcome_the_data_plane_can_report_is_accepted() {
        for outcome in ["deleted", "running", "failed"] {
            assert!(
                ReportDeploymentOutcomeCommand::parse(
                    DataPlaneId(uuid::Uuid::new_v4()),
                    DeploymentId(uuid::Uuid::new_v4()),
                    outcome,
                    None,
                )
                .is_ok(),
                "{outcome}"
            );
        }
    }

    #[test]
    fn an_agents_report_is_read_as_the_data_plane_sends_it() {
        let deployment = DeploymentId(Uuid::new_v4());
        let policy = Uuid::new_v4();

        let outcome = agents_outcome(
            deployment,
            request(serde_json::json!({
                "deployment_id": deployment.0,
                "kind": "deployment.agents",
                "revision": 4,
                "phase": "Ready",
                "gateway_client_ready": true,
                "mcp_url": "https://auth.example.com/mcp",
                "policies": [
                    { "id": policy, "phase": "Invalid", "message": "unexpected token" }
                ]
            })),
        )
        .expect("accepted");

        assert_eq!(outcome.revision, 4);
        assert!(outcome.gateway_client_ready);
        assert_eq!(outcome.policies.len(), 1);
        assert_eq!(
            outcome.policies[0].message.as_deref(),
            Some("unexpected token")
        );
    }

    #[test]
    fn an_agents_report_carries_what_each_customer_server_offered() {
        let deployment = DeploymentId(Uuid::new_v4());
        let server = Uuid::new_v4();

        let outcome = agents_outcome(
            deployment,
            request(serde_json::json!({
                "kind": "deployment.agents",
                "revision": 4,
                "phase": "Ready",
                "servers": [
                    {
                        "id": server,
                        "phase": "Ready",
                        "tools": [
                            { "name": "list_invoices", "read_only": true },
                            { "name": "delete_invoice", "destructive": true, "description": "removes" }
                        ],
                        "dropped": 1,
                        "discovered_at": "2026-10-23T10:00:00Z",
                        "discovery_requested_at": "2026-10-23T09:59:59.500Z",
                        "protocol_version": "2025-11-25"
                    },
                    { "id": Uuid::new_v4(), "phase": "Unreachable", "message": "timed out" }
                ]
            })),
        )
        .expect("accepted");

        assert_eq!(outcome.servers.len(), 2);
        let discovery = outcome.servers[0].discovery.as_ref().expect("discovered");
        assert_eq!(discovery.tools.len(), 2);
        assert!(discovery.tools[0].read_only);
        assert!(discovery.tools[1].destructive);
        assert_eq!(discovery.dropped, 1);
        assert_eq!(discovery.protocol_version.as_deref(), Some("2025-11-25"));
        assert!(outcome.servers[0].answers.is_some());
        assert_eq!(outcome.servers[1].discovery, None);
    }

    #[test]
    fn a_server_report_with_an_unknown_phase_is_refused() {
        let deployment = DeploymentId(Uuid::new_v4());

        let refused = agents_outcome(
            deployment,
            request(serde_json::json!({
                "kind": "deployment.agents",
                "revision": 1,
                "phase": "Ready",
                "servers": [{ "id": Uuid::new_v4(), "phase": "Exploded" }]
            })),
        );

        assert!(matches!(refused, Err(ApiError::BadRequest { .. })));
    }

    #[test]
    fn an_agents_report_needs_a_revision_a_known_phase_and_its_own_deployment() {
        let deployment = DeploymentId(Uuid::new_v4());

        for body in [
            serde_json::json!({ "kind": "deployment.agents", "phase": "Ready" }),
            serde_json::json!({ "kind": "deployment.agents", "revision": 1 }),
            serde_json::json!({ "kind": "deployment.agents", "revision": 1, "phase": "Exploded" }),
            serde_json::json!({ "kind": "deployment.agents", "revision": 1, "phase": "Ready",
                "policies": [{ "id": Uuid::new_v4(), "phase": "Pending" }] }),
            serde_json::json!({ "kind": "deployment.agents", "revision": 1, "phase": "Ready",
                "deployment_id": Uuid::new_v4() }),
        ] {
            assert!(matches!(
                agents_outcome(deployment, request(body)),
                Err(ApiError::BadRequest { .. })
            ));
        }
    }
}
