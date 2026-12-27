use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use crate::{
    CoreError, generate_uuid_v7,
    organisation::OrganisationId,
    support::{
        AuthorKind, CLAIM_BATCH, EventKind, LEASE_MINUTES, MessageBody, MessageId, OutboxEntry,
        OutboxId, Requester, Scope, SupportError, SupportEvent, Ticket, TicketId, TicketMessage,
        TicketPage, TicketStatus, TicketThread,
        commands::{CreateTicketCommand, ListTicketsCommand},
        gives_up,
        ports::{SupportPolicy, SupportRepository, SupportService},
        retry_delay, short_error,
    },
    user::{User, ports::UserRepository},
};

pub struct SupportServiceImpl<R, P, U>
where
    R: SupportRepository,
    P: SupportPolicy,
    U: UserRepository,
{
    tickets: R,
    policy: P,
    users: U,
}

impl<R, P, U> SupportServiceImpl<R, P, U>
where
    R: SupportRepository,
    P: SupportPolicy,
    U: UserRepository,
{
    pub fn new(tickets: R, policy: P, users: U) -> Self {
        Self {
            tickets,
            policy,
            users,
        }
    }

    async fn authorised(
        &self,
        identity: &Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.policy
            .can_use_support(identity.clone(), organisation_id)
            .await
    }

    async fn caller(&self, identity: &Identity) -> Result<User, CoreError> {
        self.users
            .find_by_sub(identity.id())
            .await?
            .ok_or(CoreError::InvalidIdentity)
    }

    async fn existing(
        &self,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<Ticket, CoreError> {
        self.tickets
            .lock_ticket(organisation_id, id)
            .await?
            .ok_or_else(|| SupportError::NotFound { id }.into())
    }

    async fn announce(
        &self,
        kind: EventKind,
        ticket: &Ticket,
        message: Option<&TicketMessage>,
        at: chrono::DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let event = SupportEvent::record(OutboxId(generate_uuid_v7()), kind, ticket, message, at)?;

        self.tickets
            .enqueue(ticket.id, message.map(|m| m.id), &event, at)
            .await
    }
}

impl<R, P, U> SupportService for SupportServiceImpl<R, P, U>
where
    R: SupportRepository,
    P: SupportPolicy,
    U: UserRepository,
{
    async fn create_ticket(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateTicketCommand,
    ) -> Result<TicketThread, CoreError> {
        self.authorised(&identity, organisation_id).await?;

        if let Scope::Deployment(deployment) = command.scope
            && !self
                .tickets
                .owns_deployment(organisation_id, deployment)
                .await?
        {
            return Err(CoreError::DeploymentNotFound { id: deployment.0 });
        }

        let user = self.caller(&identity).await?;
        let at = Utc::now();
        let id = TicketId(generate_uuid_v7());

        let ticket = Ticket {
            id,
            reference: self.tickets.next_reference().await?,
            organisation_id,
            requester: Requester {
                id: user.id,
                name: user.name.clone(),
            },
            scope: command.scope,
            category: command.category,
            severity: command.severity,
            subject: command.subject,
            status: TicketStatus::Open,
            application: command.application,
            context: command.context,
            hints: command.hints,
            created_at: at,
            updated_at: at,
        };
        let message = TicketMessage {
            id: MessageId(generate_uuid_v7()),
            ticket_id: id,
            author_kind: AuthorKind::Customer,
            author_name: user.name,
            body: command.description,
            triage: None,
            created_at: at,
        };

        self.tickets.insert_ticket(&ticket).await?;
        self.tickets.insert_message(&message).await?;
        self.announce(EventKind::TicketCreated, &ticket, Some(&message), at)
            .await?;

        Ok(TicketThread {
            ticket,
            messages: vec![message],
        })
    }

    async fn list_tickets(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: ListTicketsCommand,
    ) -> Result<TicketPage, CoreError> {
        self.authorised(&identity, organisation_id).await?;

        self.tickets.list(organisation_id, &command).await
    }

    async fn get_ticket(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<TicketThread, CoreError> {
        self.authorised(&identity, organisation_id).await?;
        let ticket = self.existing(organisation_id, id).await?;
        let messages = self.tickets.messages(id).await?;

        Ok(TicketThread { ticket, messages })
    }

    async fn reply(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
        body: MessageBody,
    ) -> Result<TicketMessage, CoreError> {
        self.authorised(&identity, organisation_id).await?;
        let user = self.caller(&identity).await?;
        let mut ticket = self.existing(organisation_id, id).await?;
        let at = Utc::now();

        ticket.reply(at)?;

        let message = TicketMessage {
            id: MessageId(generate_uuid_v7()),
            ticket_id: id,
            author_kind: AuthorKind::Customer,
            author_name: user.name,
            body,
            triage: None,
            created_at: at,
        };

        self.tickets.insert_message(&message).await?;
        self.tickets.set_status(id, ticket.status, at).await?;
        self.announce(EventKind::MessageCreated, &ticket, Some(&message), at)
            .await?;

        Ok(message)
    }

    async fn resolve(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<Ticket, CoreError> {
        self.authorised(&identity, organisation_id).await?;
        let mut ticket = self.existing(organisation_id, id).await?;
        let at = Utc::now();

        ticket.resolve(at)?;

        self.tickets.set_status(id, ticket.status, at).await?;
        self.announce(EventKind::StatusChanged, &ticket, None, at)
            .await?;

        Ok(ticket)
    }

    async fn reopen(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<Ticket, CoreError> {
        self.authorised(&identity, organisation_id).await?;
        let mut ticket = self.existing(organisation_id, id).await?;
        let at = Utc::now();

        ticket.reopen(at)?;

        self.tickets.set_status(id, ticket.status, at).await?;
        self.announce(EventKind::StatusChanged, &ticket, None, at)
            .await?;

        Ok(ticket)
    }

    async fn claim_due_events(&self, now: DateTime<Utc>) -> Result<Vec<OutboxEntry>, CoreError> {
        let lease_until = now + chrono::Duration::minutes(LEASE_MINUTES);

        self.tickets
            .claim_due_events(now, CLAIM_BATCH, lease_until)
            .await
    }

    async fn mark_event_sent(&self, id: OutboxId, at: DateTime<Utc>) -> Result<(), CoreError> {
        self.tickets.mark_sent(id, at).await
    }

    async fn mark_event_failed(
        &self,
        entry: &OutboxEntry,
        error: &str,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let attempts = entry.attempts.saturating_add(1);

        self.tickets
            .mark_failed(
                entry.id,
                attempts,
                now + retry_delay(attempts),
                &short_error(error),
                gives_up(attempts),
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::{Arc, Mutex};

    use chrono::{DateTime, Utc};
    use serde_json::Value;
    use uuid::Uuid;

    use super::*;
    use crate::{
        deployments::DeploymentId,
        support::{Application, BoundedJson, Category, Scope, Severity, Subject, TicketReference},
        user::UserId,
    };

    #[derive(Default)]
    struct World {
        tickets: Vec<Ticket>,
        messages: Vec<TicketMessage>,
        outbox: Vec<(TicketId, EventKind, Value)>,
        issued: u32,
        unowned: Vec<DeploymentId>,
        failures: Vec<(OutboxId, i32, DateTime<Utc>, String, bool)>,
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<World>>);

    impl Shared {
        fn outbox_kinds(&self) -> Vec<EventKind> {
            self.0
                .lock()
                .unwrap()
                .outbox
                .iter()
                .map(|(_, kind, _)| *kind)
                .collect()
        }

        fn stored(&self) -> usize {
            self.0.lock().unwrap().tickets.len()
        }
    }

    impl SupportRepository for Shared {
        async fn next_reference(&self) -> Result<TicketReference, CoreError> {
            let mut world = self.0.lock().unwrap();
            world.issued += 1;
            Ok(TicketReference::try_from(format!("AUT-{:06}", world.issued)).unwrap())
        }

        async fn owns_deployment(
            &self,
            _organisation_id: OrganisationId,
            deployment: DeploymentId,
        ) -> Result<bool, CoreError> {
            Ok(!self.0.lock().unwrap().unowned.contains(&deployment))
        }

        async fn insert_ticket(&self, ticket: &Ticket) -> Result<(), CoreError> {
            self.0.lock().unwrap().tickets.push(ticket.clone());
            Ok(())
        }

        async fn insert_message(&self, message: &TicketMessage) -> Result<(), CoreError> {
            self.0.lock().unwrap().messages.push(message.clone());
            Ok(())
        }

        async fn enqueue(
            &self,
            ticket: TicketId,
            _message: Option<MessageId>,
            event: &SupportEvent,
            _at: DateTime<Utc>,
        ) -> Result<(), CoreError> {
            self.0
                .lock()
                .unwrap()
                .outbox
                .push((ticket, event.kind, event.payload.clone()));
            Ok(())
        }

        async fn lock_ticket(
            &self,
            organisation_id: OrganisationId,
            id: TicketId,
        ) -> Result<Option<Ticket>, CoreError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .tickets
                .iter()
                .find(|t| t.id == id && t.organisation_id == organisation_id)
                .cloned())
        }

        async fn messages(&self, id: TicketId) -> Result<Vec<TicketMessage>, CoreError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .messages
                .iter()
                .filter(|m| m.ticket_id == id)
                .cloned()
                .collect())
        }

        async fn set_status(
            &self,
            id: TicketId,
            status: TicketStatus,
            at: DateTime<Utc>,
        ) -> Result<(), CoreError> {
            let mut world = self.0.lock().unwrap();
            if let Some(ticket) = world.tickets.iter_mut().find(|t| t.id == id) {
                ticket.status = status;
                ticket.updated_at = at;
            }
            Ok(())
        }

        async fn list(
            &self,
            organisation_id: OrganisationId,
            command: &ListTicketsCommand,
        ) -> Result<TicketPage, CoreError> {
            let mut tickets: Vec<_> = self
                .0
                .lock()
                .unwrap()
                .tickets
                .iter()
                .filter(|t| t.organisation_id == organisation_id)
                .cloned()
                .collect();
            tickets.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
            tickets.truncate(command.limit);

            Ok(TicketPage {
                tickets,
                next_cursor: None,
            })
        }

        async fn claim_due_events(
            &self,
            _now: DateTime<Utc>,
            _limit: usize,
            _lease_until: DateTime<Utc>,
        ) -> Result<Vec<OutboxEntry>, CoreError> {
            Ok(Vec::new())
        }

        async fn mark_sent(&self, _id: OutboxId, _at: DateTime<Utc>) -> Result<(), CoreError> {
            Ok(())
        }

        async fn mark_failed(
            &self,
            id: OutboxId,
            attempts: i32,
            next_attempt_at: DateTime<Utc>,
            error: &str,
            give_up: bool,
        ) -> Result<(), CoreError> {
            self.0.lock().unwrap().failures.push((
                id,
                attempts,
                next_attempt_at,
                error.to_string(),
                give_up,
            ));
            Ok(())
        }
    }

    impl UserRepository for Shared {
        async fn upsert_by_email(&self, _user: &User) -> Result<User, CoreError> {
            unreachable!("nothing here writes a user")
        }

        async fn find_by_sub(&self, sub: &str) -> Result<Option<User>, CoreError> {
            Ok((sub != "stranger").then(|| User {
                id: UserId(Uuid::from_u128(77)),
                email: format!("{sub}@test"),
                name: "Ada".to_string(),
                sub: sub.to_string(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }))
        }

        async fn find_by_email(&self, _email: &str) -> Result<Option<User>, CoreError> {
            unreachable!("nothing here looks a user up by email")
        }
    }

    struct Holding(bool);

    impl SupportPolicy for Holding {
        async fn can_use_support(
            &self,
            _identity: Identity,
            _organisation_id: OrganisationId,
        ) -> Result<(), CoreError> {
            if self.0 {
                return Ok(());
            }

            Err(CoreError::PermissionDenied {
                reason: "insufficient permissions".to_string(),
            })
        }
    }

    fn identity(sub: &str) -> Identity {
        Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: sub.to_string(),
            username: sub.to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn service(allowed: bool) -> (SupportServiceImpl<Shared, Holding, Shared>, Shared) {
        let world = Shared::default();

        (
            SupportServiceImpl::new(world.clone(), Holding(allowed), world.clone()),
            world,
        )
    }

    fn organisation(n: u128) -> OrganisationId {
        OrganisationId(Uuid::from_u128(n))
    }

    fn command() -> CreateTicketCommand {
        CreateTicketCommand {
            scope: Scope::Deployment(DeploymentId(Uuid::from_u128(5))),
            category: Category::from_str("outage").unwrap(),
            severity: Severity::Blocked,
            subject: Subject::from_str("It is down").unwrap(),
            description: MessageBody::from_str("Since noon").unwrap(),
            application: Some(Application::from_str("billing-ui").unwrap()),
            context: BoundedJson::empty_object(),
            hints: BoundedJson::empty_array(),
        }
    }

    fn body(text: &str) -> MessageBody {
        MessageBody::from_str(text).unwrap()
    }

    async fn opened(
        service: &SupportServiceImpl<Shared, Holding, Shared>,
        org: OrganisationId,
    ) -> Ticket {
        service
            .create_ticket(identity("ada"), org, command())
            .await
            .unwrap()
            .ticket
    }

    #[tokio::test]
    async fn creating_a_ticket_stores_it_with_its_first_message_and_one_event() {
        let (service, world) = service(true);

        let thread = service
            .create_ticket(identity("ada"), organisation(1), command())
            .await
            .unwrap();

        assert_eq!(thread.ticket.status, TicketStatus::Open);
        assert_eq!(thread.ticket.requester.name, "Ada");
        assert_eq!(thread.ticket.reference.as_str(), "AUT-000001");
        assert_eq!(thread.messages.len(), 1);
        assert_eq!(thread.messages[0].author_kind, AuthorKind::Customer);
        assert_eq!(thread.messages[0].author_name, "Ada");
        assert_eq!(thread.messages[0].body.as_str(), "Since noon");
        assert_eq!(world.outbox_kinds(), [EventKind::TicketCreated]);
    }

    #[tokio::test]
    async fn a_deployment_the_organisation_does_not_own_is_not_found() {
        let (service, world) = service(true);
        world
            .0
            .lock()
            .unwrap()
            .unowned
            .push(DeploymentId(Uuid::from_u128(5)));

        let created = service
            .create_ticket(identity("ada"), organisation(1), command())
            .await;

        assert!(matches!(created, Err(CoreError::DeploymentNotFound { .. })));
        assert_eq!(world.stored(), 0);
        assert!(world.outbox_kinds().is_empty());
    }

    #[tokio::test]
    async fn without_the_right_nothing_is_written_or_read() {
        let (service, world) = service(false);

        let created = service
            .create_ticket(identity("ada"), organisation(1), command())
            .await;
        let listed = service
            .list_tickets(
                identity("ada"),
                organisation(1),
                ListTicketsCommand::new(None),
            )
            .await;

        assert!(matches!(created, Err(CoreError::PermissionDenied { .. })));
        assert!(matches!(listed, Err(CoreError::PermissionDenied { .. })));
        assert_eq!(world.stored(), 0);
        assert!(world.outbox_kinds().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_caller_is_an_invalid_identity() {
        let (service, world) = service(true);

        let created = service
            .create_ticket(identity("stranger"), organisation(1), command())
            .await;

        assert!(matches!(created, Err(CoreError::InvalidIdentity)));
        assert_eq!(world.stored(), 0);
    }

    #[tokio::test]
    async fn a_ticket_of_another_organisation_is_not_found() {
        let (service, world) = service(true);
        let ticket = opened(&service, organisation(1)).await;
        let before = world.outbox_kinds().len();

        let read = service
            .get_ticket(identity("eve"), organisation(2), ticket.id)
            .await;
        let replied = service
            .reply(identity("eve"), organisation(2), ticket.id, body("hi"))
            .await;
        let resolved = service
            .resolve(identity("eve"), organisation(2), ticket.id)
            .await;
        let reopened = service
            .reopen(identity("eve"), organisation(2), ticket.id)
            .await;

        for refused in [
            read.map(|_| ()),
            replied.map(|_| ()),
            resolved.map(|_| ()),
            reopened.map(|_| ()),
        ] {
            assert!(matches!(
                refused,
                Err(CoreError::Support(SupportError::NotFound { .. }))
            ));
        }
        assert_eq!(world.outbox_kinds().len(), before);
    }

    #[tokio::test]
    async fn the_list_holds_only_the_organisations_tickets() {
        let (service, _) = service(true);
        opened(&service, organisation(1)).await;
        opened(&service, organisation(1)).await;
        opened(&service, organisation(2)).await;

        let page = service
            .list_tickets(
                identity("ada"),
                organisation(1),
                ListTicketsCommand::new(None),
            )
            .await
            .unwrap();

        assert_eq!(page.tickets.len(), 2);
        assert!(page.tickets[0].updated_at >= page.tickets[1].updated_at);
    }

    #[tokio::test]
    async fn a_ticket_is_read_with_its_messages_in_order() {
        let (service, _) = service(true);
        let ticket = opened(&service, organisation(1)).await;
        service
            .reply(identity("ada"), organisation(1), ticket.id, body("second"))
            .await
            .unwrap();

        let thread = service
            .get_ticket(identity("ada"), organisation(1), ticket.id)
            .await
            .unwrap();

        let bodies: Vec<_> = thread.messages.iter().map(|m| m.body.as_str()).collect();
        assert_eq!(bodies, ["Since noon", "second"]);
    }

    #[tokio::test]
    async fn a_reply_adds_a_message_event_and_bumps_the_ticket() {
        let (service, world) = service(true);
        let ticket = opened(&service, organisation(1)).await;

        let message = service
            .reply(identity("ada"), organisation(1), ticket.id, body("more"))
            .await
            .unwrap();

        assert_eq!(message.author_kind, AuthorKind::Customer);
        assert_eq!(
            world.outbox_kinds(),
            [EventKind::TicketCreated, EventKind::MessageCreated]
        );
        let stored = world.0.lock().unwrap().tickets[0].clone();
        assert!(stored.updated_at >= ticket.updated_at);
    }

    #[tokio::test]
    async fn a_reply_reopens_a_waiting_ticket() {
        let (service, world) = service(true);
        let ticket = opened(&service, organisation(1)).await;
        world.0.lock().unwrap().tickets[0].status = TicketStatus::Wait;

        service
            .reply(identity("ada"), organisation(1), ticket.id, body("back"))
            .await
            .unwrap();

        assert_eq!(
            world.0.lock().unwrap().tickets[0].status,
            TicketStatus::Open
        );
    }

    #[tokio::test]
    async fn a_reply_on_a_done_ticket_is_refused_and_writes_nothing() {
        let (service, world) = service(true);
        let ticket = opened(&service, organisation(1)).await;
        service
            .resolve(identity("ada"), organisation(1), ticket.id)
            .await
            .unwrap();

        let refused = service
            .reply(identity("ada"), organisation(1), ticket.id, body("late"))
            .await;

        assert!(matches!(
            refused,
            Err(CoreError::Support(SupportError::TicketClosed { .. }))
        ));
        assert_eq!(world.0.lock().unwrap().messages.len(), 1);
        assert_eq!(world.outbox_kinds().len(), 2);
    }

    #[tokio::test]
    async fn a_ticket_is_resolved_once_and_the_change_is_announced_without_a_message() {
        let (service, world) = service(true);
        let ticket = opened(&service, organisation(1)).await;

        let resolved = service
            .resolve(identity("ada"), organisation(1), ticket.id)
            .await
            .unwrap();
        let again = service
            .resolve(identity("ada"), organisation(1), ticket.id)
            .await;

        assert_eq!(resolved.status, TicketStatus::Done);
        assert!(matches!(
            again,
            Err(CoreError::Support(SupportError::AlreadyDone { .. }))
        ));
        assert_eq!(
            world.outbox_kinds(),
            [EventKind::TicketCreated, EventKind::StatusChanged]
        );
        let payload = world.0.lock().unwrap().outbox[1].2.clone();
        assert!(payload.get("message").is_none());
        assert_eq!(payload["ticket"]["status"], "done");
    }

    #[tokio::test]
    async fn a_ticket_is_reopened_only_when_done() {
        let (service, world) = service(true);
        let ticket = opened(&service, organisation(1)).await;

        let early = service
            .reopen(identity("ada"), organisation(1), ticket.id)
            .await;
        service
            .resolve(identity("ada"), organisation(1), ticket.id)
            .await
            .unwrap();
        let reopened = service
            .reopen(identity("ada"), organisation(1), ticket.id)
            .await
            .unwrap();

        assert!(matches!(
            early,
            Err(CoreError::Support(SupportError::NotDone { .. }))
        ));
        assert_eq!(reopened.status, TicketStatus::Open);
        assert_eq!(
            world.outbox_kinds(),
            [
                EventKind::TicketCreated,
                EventKind::StatusChanged,
                EventKind::StatusChanged
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_delivery_counts_the_attempt_and_backs_off() {
        let (service, world) = service(true);
        let now = Utc::now();
        let entry = OutboxEntry {
            id: OutboxId(Uuid::from_u128(9)),
            kind: EventKind::TicketCreated,
            payload: Value::Null,
            attempts: 2,
        };

        service
            .mark_event_failed(&entry, &"x".repeat(900), now)
            .await
            .unwrap();
        let last = OutboxEntry {
            attempts: 7,
            ..entry
        };
        service.mark_event_failed(&last, "boom", now).await.unwrap();

        let failures = &world.0.lock().unwrap().failures;
        let (_, attempts, next, error, give_up) = &failures[0];
        assert_eq!((*attempts, *give_up), (3, false));
        assert_eq!(*next, now + chrono::Duration::minutes(30));
        assert_eq!(error.chars().count(), 500);
        let (_, attempts, next, _, give_up) = &failures[1];
        assert_eq!((*attempts, *give_up), (8, true));
        assert_eq!(*next, now + chrono::Duration::hours(12));
    }
}
