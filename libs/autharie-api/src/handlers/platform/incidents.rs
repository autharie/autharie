use autharie_auth::Identity;
use autharie_core::{
    dataplane::value_objects::DataPlaneId,
    deployments::DeploymentId,
    incidents::{
        DiscordRefs, IncidentDetail, IncidentId, IncidentText, IncidentTitle, IncidentView,
        NoteSource, Severity,
        ports::IncidentFilter,
        postmortem::{Postmortem, PostmortemUrl},
        service::{IncidentViewPage, OpenIncident},
    },
    oncall::feed::SignalView,
    signals::{SignalId, SignalSubject},
};
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, handlers::default_limit, response::Response, state::AppState};

const MAX_LIMIT: usize = 100;

#[derive(TypedPath)]
#[typed_path("/platform/incidents")]
pub struct IncidentsRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/incidents/{incident_id}")]
pub struct IncidentRoute {
    pub incident_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/incidents/{incident_id}/take")]
pub struct IncidentTakeRoute {
    pub incident_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/incidents/{incident_id}/severity")]
pub struct IncidentSeverityRoute {
    pub incident_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/incidents/{incident_id}/notes")]
pub struct IncidentNotesRoute {
    pub incident_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/incidents/{incident_id}/resolve")]
pub struct IncidentResolveRoute {
    pub incident_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/incidents/{incident_id}/postmortem")]
pub struct IncidentPostmortemRoute {
    pub incident_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/incidents/{incident_id}/postmortem/published")]
pub struct IncidentPostmortemPublishedRoute {
    pub incident_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/incidents/{incident_id}/links/discord")]
pub struct IncidentDiscordLinkRoute {
    pub incident_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/signals/{signal_id}")]
pub struct SignalRoute {
    pub signal_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/signals/{signal_id}/incident")]
pub struct SignalIncidentRoute {
    pub signal_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/signals/{signal_id}/attach")]
pub struct SignalAttachRoute {
    pub signal_id: Uuid,
}

#[derive(Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IncidentSubjectRequest {
    Dataplane { id: Uuid },
    Deployment { id: Uuid },
    Action { id: Uuid },
}

impl From<IncidentSubjectRequest> for SignalSubject {
    fn from(subject: IncidentSubjectRequest) -> Self {
        match subject {
            IncidentSubjectRequest::Dataplane { id } => Self::Dataplane {
                id: DataPlaneId(id),
            },
            IncidentSubjectRequest::Deployment { id } => Self::Deployment {
                id: DeploymentId(id),
            },
            IncidentSubjectRequest::Action { id } => Self::Action { id },
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct OpenIncidentRequest {
    title: String,
    #[schema(value_type = Severity)]
    severity: String,
    description: Option<String>,
    subject: Option<IncidentSubjectRequest>,
    #[serde(default)]
    signal_ids: Vec<Uuid>,
    follows: Option<Uuid>,
}

#[derive(Deserialize, ToSchema)]
pub struct OpenIncidentFromSignalRequest {
    title: String,
    #[schema(value_type = Severity)]
    severity: String,
}

#[derive(Deserialize, ToSchema)]
pub struct AttachSignalRequest {
    incident_id: Uuid,
}

#[derive(Deserialize, ToSchema)]
pub struct ChangeSeverityRequest {
    #[schema(value_type = Severity)]
    severity: String,
}

#[derive(Deserialize, ToSchema)]
pub struct NoteSourceRequest {
    author: String,
    written_at: DateTime<Utc>,
}

#[derive(Deserialize, ToSchema)]
pub struct AddNoteRequest {
    text: String,
    source: Option<NoteSourceRequest>,
}

#[derive(Deserialize, ToSchema)]
pub struct ResolveIncidentRequest {
    summary: String,
}

#[derive(Deserialize, ToSchema)]
pub struct PostmortemPublishedRequest {
    url: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct DiscordLinkRequest {
    channel_id: String,
    message_id: String,
    thread_id: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListIncidentsQuery {
    state: Option<String>,

    #[serde(default = "default_limit")]
    limit: usize,

    cursor: Option<String>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ListIncidentsResponse {
    data: Vec<IncidentView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

impl From<IncidentViewPage> for ListIncidentsResponse {
    fn from(page: IncidentViewPage) -> Self {
        Self {
            data: page.incidents,
            next_cursor: page.next_cursor,
        }
    }
}

fn open_command(request: OpenIncidentRequest) -> Result<OpenIncident, ApiError> {
    Ok(OpenIncident {
        title: IncidentTitle::from_str(request.title.as_str())?,
        severity: request.severity.parse::<Severity>()?,
        description: request
            .description
            .as_deref()
            .map(IncidentText::from_str)
            .transpose()?,
        subject: request.subject.map(SignalSubject::from),
        signals: request.signal_ids.into_iter().map(SignalId).collect(),
        follows: request.follows.map(IncidentId),
    })
}

fn list_arguments(query: &ListIncidentsQuery) -> Result<(IncidentFilter, usize), ApiError> {
    if query.limit == 0 || query.limit > MAX_LIMIT {
        return Err(ApiError::BadRequest {
            reason: format!("limit must be between 1 and {MAX_LIMIT}"),
        });
    }
    let filter = query
        .state
        .as_deref()
        .map(str::parse::<IncidentFilter>)
        .transpose()?
        .unwrap_or_default();
    Ok((filter, query.limit))
}

#[utoipa::path(
    post,
    path = "/incidents",
    summary = "open an incident",
    tag = "platform",
    description = "Opens an incident, optionally with signals attached and a relapse link to a \
                   resolved incident. Requires operate_fleet.",
    request_body = OpenIncidentRequest,
    responses(
        (status = 201, description = "The incident, with what a client may offer next", body = IncidentView),
        (status = 400, description = "Invalid title, severity or text", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "A signal or the incident it follows does not exist", body = ApiError),
        (status = 409, description = "A signal is closed or the incident to follow is not resolved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn open_incident_handler(
    _: IncidentsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<OpenIncidentRequest>,
) -> Result<Response<IncidentView>, ApiError> {
    let command = open_command(request)?;

    let view = state
        .service
        .open_incident(identity, command, Utc::now())
        .await?;

    Ok(Response::Created(view))
}

#[utoipa::path(
    get,
    path = "/incidents",
    summary = "list incidents",
    tag = "platform",
    description = "Newest first. Open incidents by default. Requires view_estate.",
    params(ListIncidentsQuery),
    responses(
        (status = 200, description = "A page of incidents", body = ListIncidentsResponse),
        (status = 400, description = "Invalid state, limit or cursor", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_incidents_handler(
    _: IncidentsRoute,
    Query(query): Query<ListIncidentsQuery>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ListIncidentsResponse>, ApiError> {
    let (filter, limit) = list_arguments(&query)?;

    let page = state
        .service
        .list_incidents(identity, filter, limit, query.cursor)
        .await?;

    Ok(Response::OK(page.into()))
}

#[utoipa::path(
    get,
    path = "/incidents/{incident_id}",
    summary = "read an incident and its timeline",
    tag = "platform",
    params(IncidentRoute),
    responses(
        (status = 200, description = "The incident, its actions and its timeline", body = IncidentDetail),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 404, description = "No such incident", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_incident_handler(
    IncidentRoute { incident_id }: IncidentRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<IncidentDetail>, ApiError> {
    let detail = state
        .service
        .get_incident(identity, IncidentId(incident_id))
        .await?;

    Ok(Response::OK(detail))
}

#[utoipa::path(
    post,
    path = "/incidents/{incident_id}/take",
    summary = "take an incident",
    tag = "platform",
    description = "The caller becomes the one responsible, and the incident is acknowledged. \
                   Taking an acknowledged incident hands it over. Requires operate_fleet.",
    params(IncidentTakeRoute),
    responses(
        (status = 200, description = "The incident", body = IncidentView),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such incident", body = ApiError),
        (status = 409, description = "The incident is resolved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn take_incident_handler(
    IncidentTakeRoute { incident_id }: IncidentTakeRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<IncidentView>, ApiError> {
    let view = state
        .service
        .take_incident(identity, IncidentId(incident_id), Utc::now())
        .await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    post,
    path = "/incidents/{incident_id}/severity",
    summary = "change the severity of an incident",
    tag = "platform",
    description = "Requires operate_fleet.",
    params(IncidentSeverityRoute),
    request_body = ChangeSeverityRequest,
    responses(
        (status = 200, description = "The incident", body = IncidentView),
        (status = 400, description = "Invalid severity", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such incident", body = ApiError),
        (status = 409, description = "The incident is resolved or already has this severity", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn change_incident_severity_handler(
    IncidentSeverityRoute { incident_id }: IncidentSeverityRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<ChangeSeverityRequest>,
) -> Result<Response<IncidentView>, ApiError> {
    let severity = request.severity.parse::<Severity>()?;

    let view = state
        .service
        .change_incident_severity(identity, IncidentId(incident_id), severity, Utc::now())
        .await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    post,
    path = "/incidents/{incident_id}/notes",
    summary = "add a note to the timeline of an incident",
    tag = "platform",
    description = "With `source`, the note copies a chat message and keeps its author and the \
                   time it was written. Requires operate_fleet.",
    params(IncidentNotesRoute),
    request_body = AddNoteRequest,
    responses(
        (status = 200, description = "The incident", body = IncidentView),
        (status = 400, description = "Invalid text or author", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such incident", body = ApiError),
        (status = 409, description = "The incident is resolved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn add_incident_note_handler(
    IncidentNotesRoute { incident_id }: IncidentNotesRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<AddNoteRequest>,
) -> Result<Response<IncidentView>, ApiError> {
    let text = IncidentText::from_str(request.text.as_str())?;
    let source = request
        .source
        .map(|source| NoteSource::new(&source.author, source.written_at))
        .transpose()?;

    let view = state
        .service
        .add_incident_note(identity, IncidentId(incident_id), text, source, Utc::now())
        .await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    post,
    path = "/incidents/{incident_id}/resolve",
    summary = "resolve an incident",
    tag = "platform",
    description = "A resolved incident never reopens: a relapse is a new incident that follows \
                   it. Requires operate_fleet.",
    params(IncidentResolveRoute),
    request_body = ResolveIncidentRequest,
    responses(
        (status = 200, description = "The incident, with no action left to offer", body = IncidentView),
        (status = 400, description = "Invalid summary", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such incident", body = ApiError),
        (status = 409, description = "The incident is already resolved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn resolve_incident_handler(
    IncidentResolveRoute { incident_id }: IncidentResolveRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<ResolveIncidentRequest>,
) -> Result<Response<IncidentView>, ApiError> {
    let summary = IncidentText::from_str(request.summary.as_str())?;

    let view = state
        .service
        .resolve_incident(identity, IncidentId(incident_id), summary, Utc::now())
        .await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    get,
    path = "/incidents/{incident_id}/postmortem",
    summary = "draft the post-mortem of a resolved incident",
    tag = "platform",
    description = "A Markdown draft built from the incident record: summary, impact, the whole \
                   timeline and the attached signals, with empty cause, what worked and actions \
                   sections. Requires view_estate.",
    params(IncidentPostmortemRoute),
    responses(
        (status = 200, description = "The file name and the Markdown draft", body = Postmortem),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 404, description = "No such incident", body = ApiError),
        (status = 409, description = "The incident is not resolved yet", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_incident_postmortem_handler(
    IncidentPostmortemRoute { incident_id }: IncidentPostmortemRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<Postmortem>, ApiError> {
    let postmortem = state
        .service
        .incident_postmortem(identity, IncidentId(incident_id))
        .await?;

    Ok(Response::OK(postmortem))
}

#[utoipa::path(
    post,
    path = "/incidents/{incident_id}/postmortem/published",
    summary = "record that the post-mortem of an incident is published",
    tag = "platform",
    description = "Idempotent: the first call writes a timeline entry and a fleet audit entry, \
                   later calls change nothing. Requires operate_fleet.",
    params(IncidentPostmortemPublishedRoute),
    request_body = PostmortemPublishedRequest,
    responses(
        (status = 200, description = "The incident", body = IncidentView),
        (status = 400, description = "The url is not an http(s) link", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such incident", body = ApiError),
        (status = 409, description = "The incident is not resolved yet", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn publish_incident_postmortem_handler(
    IncidentPostmortemPublishedRoute { incident_id }: IncidentPostmortemPublishedRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<PostmortemPublishedRequest>,
) -> Result<Response<IncidentView>, ApiError> {
    let url = request
        .url
        .as_deref()
        .map(PostmortemUrl::from_str)
        .transpose()?;

    let view = state
        .service
        .publish_incident_postmortem(identity, IncidentId(incident_id), url, Utc::now())
        .await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    put,
    path = "/incidents/{incident_id}/links/discord",
    summary = "record where Discord shows an incident",
    tag = "platform",
    description = "Opaque identifiers the control plane hands back and never reads. Writes no \
                   event. The on-call bot, or an operator with operate_fleet.",
    params(IncidentDiscordLinkRoute),
    request_body = DiscordLinkRequest,
    responses(
        (status = 204, description = "Recorded"),
        (status = 400, description = "An identifier is empty or longer than 32 characters", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not link incidents", body = ApiError),
        (status = 404, description = "No such incident", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn link_incident_to_discord_handler(
    IncidentDiscordLinkRoute { incident_id }: IncidentDiscordLinkRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<DiscordLinkRequest>,
) -> Result<Response<()>, ApiError> {
    let refs = DiscordRefs::new(
        &request.channel_id,
        &request.message_id,
        request.thread_id.as_deref(),
    )?;

    state
        .service
        .link_incident_to_discord(identity, IncidentId(incident_id), refs, Utc::now())
        .await?;

    Ok(Response::NoContent)
}

#[utoipa::path(
    get,
    path = "/signals/{signal_id}",
    summary = "read a signal and what may be offered on it",
    tag = "platform",
    params(SignalRoute),
    responses(
        (status = 200, description = "The signal and its actions", body = SignalView),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 404, description = "No such signal", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_signal_handler(
    SignalRoute { signal_id }: SignalRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<SignalView>, ApiError> {
    let view = state
        .service
        .get_signal(identity, SignalId(signal_id))
        .await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    post,
    path = "/signals/{signal_id}/incident",
    summary = "open an incident from a signal",
    tag = "platform",
    description = "The incident starts with the signal attached and takes its subject. \
                   Requires operate_fleet.",
    params(SignalIncidentRoute),
    request_body = OpenIncidentFromSignalRequest,
    responses(
        (status = 201, description = "The incident", body = IncidentView),
        (status = 400, description = "Invalid title or severity", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such signal", body = ApiError),
        (status = 409, description = "The signal is closed", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn open_incident_from_signal_handler(
    SignalIncidentRoute { signal_id }: SignalIncidentRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<OpenIncidentFromSignalRequest>,
) -> Result<Response<IncidentView>, ApiError> {
    let title = IncidentTitle::from_str(request.title.as_str())?;
    let severity = request.severity.parse::<Severity>()?;

    let view = state
        .service
        .open_incident_from_signal(identity, SignalId(signal_id), title, severity, Utc::now())
        .await?;

    Ok(Response::Created(view))
}

#[utoipa::path(
    post,
    path = "/signals/{signal_id}/attach",
    summary = "attach a signal to an incident",
    tag = "platform",
    description = "Attaching a signal an incident already has changes nothing. Requires \
                   operate_fleet.",
    params(SignalAttachRoute),
    request_body = AttachSignalRequest,
    responses(
        (status = 200, description = "The incident", body = IncidentView),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such signal or incident", body = ApiError),
        (status = 409, description = "The signal is closed or the incident is resolved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn attach_signal_handler(
    SignalAttachRoute { signal_id }: SignalAttachRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<AttachSignalRequest>,
) -> Result<Response<IncidentView>, ApiError> {
    let view = state
        .service
        .attach_signal_to_incident(
            identity,
            IncidentId(request.incident_id),
            SignalId(signal_id),
            Utc::now(),
        )
        .await?;

    Ok(Response::OK(view))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    fn request(title: &str, severity: &str) -> OpenIncidentRequest {
        OpenIncidentRequest {
            title: title.to_string(),
            severity: severity.to_string(),
            description: None,
            subject: None,
            signal_ids: Vec::new(),
            follows: None,
        }
    }

    #[test]
    fn a_valid_request_becomes_a_command() {
        let mut body = request("  db down ", "sev1");
        body.signal_ids = vec![Uuid::nil()];
        body.subject = Some(IncidentSubjectRequest::Action { id: Uuid::nil() });

        let command = open_command(body).unwrap();

        assert_eq!(command.title.as_str(), "db down");
        assert_eq!(command.severity, Severity::Sev1);
        assert_eq!(command.signals, [SignalId(Uuid::nil())]);
        assert_eq!(
            command.subject,
            Some(SignalSubject::Action { id: Uuid::nil() })
        );
    }

    #[test]
    fn an_empty_title_an_unknown_severity_or_a_long_description_is_a_bad_request() {
        assert!(matches!(
            open_command(request("", "sev1")),
            Err(ApiError::BadRequest { .. })
        ));
        assert!(matches!(
            open_command(request("x", "sev0")),
            Err(ApiError::BadRequest { .. })
        ));
        let mut body = request("x", "sev1");
        body.description = Some("a".repeat(2001));
        assert!(matches!(
            open_command(body),
            Err(ApiError::BadRequest { .. })
        ));
    }

    #[test]
    fn the_list_defaults_to_open_incidents_and_bounds_its_limit() {
        let query = |state: Option<&str>, limit: usize| ListIncidentsQuery {
            state: state.map(str::to_string),
            limit,
            cursor: None,
        };

        assert_eq!(
            list_arguments(&query(None, 10)).unwrap(),
            (IncidentFilter::Open, 10)
        );
        assert_eq!(
            list_arguments(&query(Some("all"), 100)).unwrap().0,
            IncidentFilter::All
        );
        assert!(list_arguments(&query(Some("closed"), 10)).is_err());
        assert!(list_arguments(&query(None, 0)).is_err());
        assert!(list_arguments(&query(None, 101)).is_err());
    }

    #[tokio::test]
    async fn a_note_without_text_is_a_bad_request_before_anything_is_written() {
        let result = add_incident_note_handler(
            IncidentNotesRoute {
                incident_id: Uuid::nil(),
            },
            State(app_state()),
            Extension(user_identity("operator-1")),
            Json(AddNoteRequest {
                text: " ".to_string(),
                source: None,
            }),
        )
        .await;

        assert!(matches!(result, Err(ApiError::BadRequest { .. })));
    }

    #[tokio::test]
    async fn a_discord_identifier_longer_than_thirty_two_characters_is_a_bad_request() {
        let result = link_incident_to_discord_handler(
            IncidentDiscordLinkRoute {
                incident_id: Uuid::nil(),
            },
            State(app_state()),
            Extension(user_identity("bot")),
            Json(DiscordLinkRequest {
                channel_id: "1".to_string(),
                message_id: "9".repeat(33),
                thread_id: None,
            }),
        )
        .await;

        assert!(matches!(result, Err(ApiError::BadRequest { .. })));
    }

    #[tokio::test]
    async fn an_unknown_severity_in_the_severity_route_is_a_bad_request() {
        let result = change_incident_severity_handler(
            IncidentSeverityRoute {
                incident_id: Uuid::nil(),
            },
            State(app_state()),
            Extension(user_identity("operator-1")),
            Json(ChangeSeverityRequest {
                severity: "urgent".to_string(),
            }),
        )
        .await;

        assert!(matches!(result, Err(ApiError::BadRequest { .. })));
    }
}
