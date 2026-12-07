use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use crate::{
    CoreError,
    deployments::DeploymentId,
    organisation::OrganisationId,
    support::{
        MessageBody, MessageId, OutboxEntry, OutboxId, SupportEvent, Ticket, TicketId,
        TicketMessage, TicketPage, TicketReference, TicketStatus, TicketThread,
        commands::{CreateTicketCommand, ListTicketsCommand},
    },
};

pub trait SupportPolicy: Send + Sync {
    fn can_use_support(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait SupportRepository: Send + Sync {
    fn next_reference(&self) -> impl Future<Output = Result<TicketReference, CoreError>> + Send;

    fn owns_deployment(
        &self,
        organisation_id: OrganisationId,
        deployment: DeploymentId,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn insert_ticket(&self, ticket: &Ticket) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn insert_message(
        &self,
        message: &TicketMessage,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn enqueue(
        &self,
        ticket: TicketId,
        message: Option<MessageId>,
        event: &SupportEvent,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn lock_ticket(
        &self,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> impl Future<Output = Result<Option<Ticket>, CoreError>> + Send;

    fn messages(
        &self,
        id: TicketId,
    ) -> impl Future<Output = Result<Vec<TicketMessage>, CoreError>> + Send;

    fn set_status(
        &self,
        id: TicketId,
        status: TicketStatus,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn list(
        &self,
        organisation_id: OrganisationId,
        command: &ListTicketsCommand,
    ) -> impl Future<Output = Result<TicketPage, CoreError>> + Send;

    fn claim_due_events(
        &self,
        now: DateTime<Utc>,
        limit: usize,
        lease_until: DateTime<Utc>,
    ) -> impl Future<Output = Result<Vec<OutboxEntry>, CoreError>> + Send;

    fn mark_sent(
        &self,
        id: OutboxId,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn mark_failed(
        &self,
        id: OutboxId,
        attempts: i32,
        next_attempt_at: DateTime<Utc>,
        error: &str,
        give_up: bool,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait SupportService: Send + Sync {
    fn create_ticket(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateTicketCommand,
    ) -> impl Future<Output = Result<TicketThread, CoreError>> + Send;

    fn list_tickets(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: ListTicketsCommand,
    ) -> impl Future<Output = Result<TicketPage, CoreError>> + Send;

    fn get_ticket(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> impl Future<Output = Result<TicketThread, CoreError>> + Send;

    fn reply(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
        body: MessageBody,
    ) -> impl Future<Output = Result<TicketMessage, CoreError>> + Send;

    fn resolve(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> impl Future<Output = Result<Ticket, CoreError>> + Send;

    fn reopen(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> impl Future<Output = Result<Ticket, CoreError>> + Send;

    fn claim_due_events(
        &self,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Vec<OutboxEntry>, CoreError>> + Send;

    fn mark_event_sent(
        &self,
        id: OutboxId,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn mark_event_failed(
        &self,
        entry: &OutboxEntry,
        error: &str,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}
