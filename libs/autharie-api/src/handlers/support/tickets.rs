use autharie_auth::Identity;
use autharie_core::{
    CoreError,
    deployments::DeploymentId,
    organisation::OrganisationId,
    support::{
        Application, AuthorKind, BoundedJson, Category, MessageBody, Scope, Subject, SupportError,
        Ticket, TicketCursor, TicketId, TicketMessage, TicketPage, TicketThread,
        commands::{CreateTicketCommand, ListTicketsCommand},
        ports::SupportService,
    },
};
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/support/tickets")]
pub struct TicketsRoute {
    pub organisation_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/support/tickets/{ticket_id}")]
pub struct TicketRoute {
    pub organisation_id: Uuid,
    pub ticket_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/support/tickets/{ticket_id}/messages")]
pub struct TicketMessagesRoute {
    pub organisation_id: Uuid,
    pub ticket_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/support/tickets/{ticket_id}/resolve")]
pub struct ResolveTicketRoute {
    pub organisation_id: Uuid,
    pub ticket_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/support/tickets/{ticket_id}/reopen")]
pub struct ReopenTicketRoute {
    pub organisation_id: Uuid,
    pub ticket_id: Uuid,
}

#[derive(Deserialize, ToSchema)]
pub struct CreateTicketRequest {
    /// `organisation` or `deployment`.
    pub scope: String,

    /// Required when the scope is `deployment`, refused otherwise. The
    /// deployment must belong to this organisation.
    pub deployment_id: Option<Uuid>,

    pub category: String,

    /// `blocked`, `degraded` or `question`.
    pub severity: String,

    pub subject: String,
    pub description: String,
    pub application: Option<String>,

    /// What the console knew when the ticket was opened. A JSON object.
    #[serde(default)]
    #[schema(value_type = Object)]
    pub context: Option<Value>,

    /// Suggestions the console had already shown. A JSON array.
    #[serde(default)]
    #[schema(value_type = Vec<Object>)]
    pub hints: Option<Value>,
}

fn document(
    field: &'static str,
    value: Option<Value>,
    empty: BoundedJson,
    is_expected: fn(&Value) -> bool,
    expected: &'static str,
) -> Result<BoundedJson, SupportError> {
    match value {
        None => Ok(empty),
        Some(value) if is_expected(&value) => BoundedJson::try_from(value),
        Some(_) => Err(SupportError::Invalid {
            field,
            reason: format!("must be {expected}"),
        }),
    }
}

impl TryFrom<CreateTicketRequest> for CreateTicketCommand {
    type Error = SupportError;

    fn try_from(request: CreateTicketRequest) -> Result<Self, Self::Error> {
        Ok(Self {
            scope: Scope::parse(&request.scope, request.deployment_id.map(DeploymentId))?,
            category: Category::try_from(request.category)?,
            severity: request.severity.parse()?,
            subject: Subject::try_from(request.subject)?,
            description: MessageBody::try_from(request.description)?,
            application: request.application.map(Application::try_from).transpose()?,
            context: document(
                "context",
                request.context,
                BoundedJson::empty_object(),
                Value::is_object,
                "a JSON object",
            )?,
            hints: document(
                "hints",
                request.hints,
                BoundedJson::empty_array(),
                Value::is_array,
                "a JSON array",
            )?,
        })
    }
}

#[derive(Deserialize, ToSchema)]
pub struct ReplyRequest {
    pub body: String,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct TicketView {
    pub id: Uuid,

    /// What the customer quotes, `AUT-` followed by at least six digits.
    pub reference: String,

    /// `organisation` or `deployment`.
    pub scope: String,
    pub deployment_id: Option<Uuid>,
    pub category: String,

    /// `blocked`, `degraded` or `question`.
    pub severity: String,
    pub subject: String,

    /// `open`, `wait` or `done`.
    pub status: String,
    pub application: Option<String>,
    pub requester_name: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,

    #[schema(value_type = Object)]
    pub context: Value,

    #[schema(value_type = Vec<Object>)]
    pub hints: Value,
}

impl From<Ticket> for TicketView {
    fn from(ticket: Ticket) -> Self {
        Self {
            id: ticket.id.0,
            reference: ticket.reference.as_str().to_string(),
            scope: ticket.scope.as_str().to_string(),
            deployment_id: ticket.scope.deployment().map(|id| id.0),
            category: ticket.category.as_str().to_string(),
            severity: ticket.severity.to_string(),
            subject: ticket.subject.as_str().to_string(),
            status: ticket.status.to_string(),
            application: ticket.application.map(|a| a.as_str().to_string()),
            requester_name: ticket.requester.name,
            created_at: ticket.created_at,
            updated_at: ticket.updated_at,
            context: ticket.context.as_value().clone(),
            hints: ticket.hints.as_value().clone(),
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct MessageView {
    pub id: Uuid,

    /// `customer`, `support` or `agent`.
    pub author_kind: String,
    pub author_name: String,
    pub body: String,

    #[schema(value_type = Option<Object>)]
    pub triage: Option<Value>,
    pub created_at: DateTime<Utc>,
}

impl From<TicketMessage> for MessageView {
    fn from(message: TicketMessage) -> Self {
        Self {
            id: message.id.0,
            author_kind: message.author_kind.to_string(),
            author_name: message.author_name,
            body: message.body.as_str().to_string(),
            triage: message.triage,
            created_at: message.created_at,
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct TicketThreadView {
    pub ticket: TicketView,
    pub messages: Vec<MessageView>,
}

impl From<TicketThread> for TicketThreadView {
    fn from(thread: TicketThread) -> Self {
        Self {
            ticket: thread.ticket.into(),
            messages: thread
                .messages
                .into_iter()
                .filter(|message| message.author_kind != AuthorKind::Note)
                .map(MessageView::from)
                .collect(),
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct TicketThreadResponse {
    pub data: TicketThreadView,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct TicketResponse {
    pub data: TicketView,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct MessageResponse {
    pub data: MessageView,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ListTicketsResponse {
    pub data: Vec<TicketView>,
    pub next_cursor: Option<String>,
}

impl From<TicketPage> for ListTicketsResponse {
    fn from(page: TicketPage) -> Self {
        Self {
            data: page.tickets.into_iter().map(TicketView::from).collect(),
            next_cursor: page.next_cursor.map(|cursor| cursor.0),
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListTicketsQuery {
    pub cursor: Option<String>,

    #[param(minimum = 1, maximum = 50, default = 20)]
    pub limit: Option<usize>,
}

impl From<ListTicketsQuery> for ListTicketsCommand {
    fn from(query: ListTicketsQuery) -> Self {
        let command = Self::new(query.limit);

        match query.cursor {
            Some(cursor) => command.with_cursor(TicketCursor::new(cursor)),
            None => command,
        }
    }
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/support/tickets",
    summary = "open a support ticket",
    tag = "support",
    description = "Any member of the organisation may open one. A deployment ticket names a deployment of this organisation that has not been deleted.",
    params(TicketsRoute),
    request_body = CreateTicketRequest,
    responses(
        (status = 201, description = "The ticket with its first message", body = TicketThreadResponse),
        (status = 400, description = "A field is missing, empty, too long or not one of the allowed values", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not a member of this organisation", body = ApiError),
        (status = 404, description = "The deployment is not one of this organisation's", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_ticket_handler(
    TicketsRoute { organisation_id }: TicketsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<CreateTicketRequest>,
) -> Result<Response<TicketThreadResponse>, ApiError> {
    let command = CreateTicketCommand::try_from(request).map_err(CoreError::from)?;

    let thread = state
        .service
        .create_ticket(identity, OrganisationId(organisation_id), command)
        .await?;

    Ok(Response::Created(TicketThreadResponse {
        data: thread.into(),
    }))
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/support/tickets",
    summary = "list the organisation's tickets",
    tag = "support",
    description = "Most recently updated first. Paginated with a keyset cursor; `limit` is between 1 and 50 and defaults to 20.",
    params(TicketsRoute, ListTicketsQuery),
    responses(
        (status = 200, description = "A page of tickets", body = ListTicketsResponse),
        (status = 400, description = "The cursor is not one this API issued", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not a member of this organisation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_tickets_handler(
    TicketsRoute { organisation_id }: TicketsRoute,
    Query(query): Query<ListTicketsQuery>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ListTicketsResponse>, ApiError> {
    let page = state
        .service
        .list_tickets(identity, OrganisationId(organisation_id), query.into())
        .await?;

    Ok(Response::OK(page.into()))
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/support/tickets/{ticket_id}",
    summary = "read a ticket with its messages",
    tag = "support",
    params(TicketRoute),
    responses(
        (status = 200, description = "The ticket and its messages, oldest first", body = TicketThreadResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not a member of this organisation", body = ApiError),
        (status = 404, description = "No such ticket in this organisation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_ticket_handler(
    TicketRoute {
        organisation_id,
        ticket_id,
    }: TicketRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<TicketThreadResponse>, ApiError> {
    let thread = state
        .service
        .get_ticket(
            identity,
            OrganisationId(organisation_id),
            TicketId(ticket_id),
        )
        .await?;

    Ok(Response::OK(TicketThreadResponse {
        data: thread.into(),
    }))
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/support/tickets/{ticket_id}/messages",
    summary = "reply on a ticket",
    tag = "support",
    description = "A resolved ticket takes no more messages: reopen it first.",
    params(TicketMessagesRoute),
    request_body = ReplyRequest,
    responses(
        (status = 201, description = "The message", body = MessageResponse),
        (status = 400, description = "The body is empty or too long", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not a member of this organisation", body = ApiError),
        (status = 404, description = "No such ticket in this organisation", body = ApiError),
        (status = 409, description = "The ticket is resolved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn reply_ticket_handler(
    TicketMessagesRoute {
        organisation_id,
        ticket_id,
    }: TicketMessagesRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<ReplyRequest>,
) -> Result<Response<MessageResponse>, ApiError> {
    let body = MessageBody::try_from(request.body).map_err(CoreError::from)?;

    let message = state
        .service
        .reply(
            identity,
            OrganisationId(organisation_id),
            TicketId(ticket_id),
            body,
        )
        .await?;

    Ok(Response::Created(MessageResponse {
        data: message.into(),
    }))
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/support/tickets/{ticket_id}/resolve",
    summary = "mark a ticket resolved",
    tag = "support",
    params(ResolveTicketRoute),
    responses(
        (status = 200, description = "The ticket, now resolved", body = TicketResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not a member of this organisation", body = ApiError),
        (status = 404, description = "No such ticket in this organisation", body = ApiError),
        (status = 409, description = "The ticket is already resolved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn resolve_ticket_handler(
    ResolveTicketRoute {
        organisation_id,
        ticket_id,
    }: ResolveTicketRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<TicketResponse>, ApiError> {
    let ticket = state
        .service
        .resolve(
            identity,
            OrganisationId(organisation_id),
            TicketId(ticket_id),
        )
        .await?;

    Ok(Response::OK(TicketResponse {
        data: ticket.into(),
    }))
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/support/tickets/{ticket_id}/reopen",
    summary = "reopen a resolved ticket",
    tag = "support",
    params(ReopenTicketRoute),
    responses(
        (status = 200, description = "The ticket, open again", body = TicketResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not a member of this organisation", body = ApiError),
        (status = 404, description = "No such ticket in this organisation", body = ApiError),
        (status = 409, description = "The ticket is not resolved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn reopen_ticket_handler(
    ReopenTicketRoute {
        organisation_id,
        ticket_id,
    }: ReopenTicketRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<TicketResponse>, ApiError> {
    let ticket = state
        .service
        .reopen(
            identity,
            OrganisationId(organisation_id),
            TicketId(ticket_id),
        )
        .await?;

    Ok(Response::OK(TicketResponse {
        data: ticket.into(),
    }))
}
