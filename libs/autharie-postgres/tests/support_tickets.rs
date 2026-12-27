use std::cell::Cell;
use std::str::FromStr;

use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    dataplane::{
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneStatus, Region},
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
    support::{
        Application, AuthorKind, BoundedJson, Category, MessageBody, MessageId, OutboxEntry,
        OutboxId, Scope, Severity, Subject, SupportError, SupportEvent, Ticket, TicketId,
        TicketMessage, TicketPage, TicketReference, TicketStatus,
        commands::{CreateTicketCommand, ListTicketsCommand},
        ports::{SupportPolicy, SupportRepository, SupportService},
        service::SupportServiceImpl,
    },
};
use autharie_persistence::{SharedTx, in_scratch_tx, with_tx};
use autharie_postgres::{
    dataplane::PostgresDataPlaneRepository, support::PostgresSupportRepository,
    user::PostgresUserRepository,
};
use chrono::{DateTime, SubsecRound, Utc};
use serde_json::json;
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

mod support;
use support::pool;

const SERIAL_LOCK: i64 = 7_207_120_702;

async fn serial() -> PgConnection {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL was checked by pool()");
    let mut connection = PgConnection::connect(&url).await.expect("a connection");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(SERIAL_LOCK)
        .execute(&mut connection)
        .await
        .expect("the lock");

    connection
}

macro_rules! pool_or_skip {
    () => {{
        let Some(pool) = pool().await else {
            return;
        };
        (pool, serial().await)
    }};
}

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

struct AllowAll;

impl SupportPolicy for AllowAll {
    async fn can_use_support(
        &self,
        _identity: Identity,
        _organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        Ok(())
    }
}

type Service<'a> =
    SupportServiceImpl<PostgresSupportRepository<'a>, AllowAll, PostgresUserRepository<'a>>;

fn service<'a>(tx: &SharedTx<'a>) -> Service<'a> {
    SupportServiceImpl::new(
        PostgresSupportRepository::new(tx),
        AllowAll,
        PostgresUserRepository::new(tx),
    )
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

struct Member {
    organisation: OrganisationId,
    user: Uuid,
    identity: Identity,
}

async fn a_member(tx: &SharedTx<'_>) -> Result<Member, CoreError> {
    let organisation = OrganisationId(Uuid::new_v4());
    let user = Uuid::new_v4();

    let mut guard = tx.lock().await;
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'Ada', $3)")
        .bind(user)
        .bind(format!("{user}@support.test"))
        .bind(user.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?;
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'support', $2, $3, 'active', 'free', 5, 5, 5, now(), now())",
    )
    .bind(organisation.0)
    .bind(organisation.0.to_string())
    .bind(user)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(Member {
        organisation,
        user,
        identity: identity(&user.to_string()),
    })
}

async fn a_deployment(
    tx: &SharedTx<'_>,
    member: &Member,
    deleted: bool,
) -> Result<DeploymentId, CoreError> {
    let mut plane = DataPlane::new(
        DataPlaneAllocation::Shared,
        Region::new(format!("support-plane-{}", Uuid::new_v4())),
        Capacity::new(64_000, 131_072, 2_000).expect("non-zero capacity"),
    );
    plane.status = DataPlaneStatus::Active;
    PostgresDataPlaneRepository::new(tx).save(&plane).await?;

    let id = Uuid::new_v4();
    let name = format!("s{}", &id.simple().to_string()[..12]);
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO deployments \
         (id, organisation_id, dataplane_id, name, kind, status, namespace, environment, \
          version, cpu_millis, memory_mib, storage_gib, created_by, created_at, updated_at, \
          deleted_at, auto_upgrade, hostname_slug, distribution) \
         VALUES ($1, $2, $3, $4, 'ferriskey', 'successful', $5, 'development', '26.0.1', \
                 500, 1024, 1, $6, now(), now(), CASE WHEN $7 THEN now() END, 'manual', $4, \
                 'shared')",
    )
    .bind(id)
    .bind(member.organisation.0)
    .bind(plane.id.0)
    .bind(&name)
    .bind(format!("support-{name}"))
    .bind(member.user)
    .bind(deleted)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(DeploymentId(id))
}

fn command() -> CreateTicketCommand {
    CreateTicketCommand {
        scope: Scope::Organisation,
        category: Category::from_str("outage").unwrap(),
        severity: Severity::Blocked,
        subject: Subject::from_str("It is down").unwrap(),
        description: MessageBody::from_str("Since noon").unwrap(),
        application: None,
        context: BoundedJson::empty_object(),
        hints: BoundedJson::empty_array(),
    }
}

fn body(text: &str) -> MessageBody {
    MessageBody::from_str(text).unwrap()
}

async fn count(tx: &SharedTx<'_>, sql: &str, id: Uuid) -> Result<i64, CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(&mut ***guard)
        .await
        .map_err(map_err)
}

async fn outbox_kinds(tx: &SharedTx<'_>, ticket: TicketId) -> Result<Vec<String>, CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query_scalar(
        "SELECT event FROM support_outbox WHERE ticket_id = $1 ORDER BY created_at, id",
    )
    .bind(ticket.0)
    .fetch_all(&mut ***guard)
    .await
    .map_err(map_err)
}

async fn force_status(tx: &SharedTx<'_>, ticket: TicketId, status: &str) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query("UPDATE support_tickets SET status = $2 WHERE id = $1")
        .bind(ticket.0)
        .bind(status)
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?;

    Ok(())
}

fn support_error(error: CoreError) -> SupportError {
    match error {
        CoreError::Support(error) => error,
        other => panic!("not a support refusal: {other}"),
    }
}

#[tokio::test]
async fn a_ticket_its_first_message_and_its_event_exist_together() {
    let (pool, _serial) = pool_or_skip!();

    let outcome: Result<(i64, i64, Vec<String>, String, String), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            let member = a_member(&tx).await?;
            let thread = service(&tx)
                .create_ticket(member.identity, member.organisation, command())
                .await?;
            let id = thread.ticket.id;
            let mut guard = tx.lock().await;
            let (outbox, payload_id): (Uuid, String) = sqlx::query_as(
                "SELECT id, payload->>'id' FROM support_outbox WHERE ticket_id = $1",
            )
            .bind(id.0)
            .fetch_one(&mut ***guard)
            .await
            .map_err(map_err)?;
            drop(guard);

            Ok((
                count(
                    &tx,
                    "SELECT count(*) FROM support_tickets WHERE id = $1",
                    id.0,
                )
                .await?,
                count(
                    &tx,
                    "SELECT count(*) FROM support_messages WHERE ticket_id = $1",
                    id.0,
                )
                .await?,
                outbox_kinds(&tx, id).await?,
                outbox.to_string(),
                payload_id,
            ))
        })
        .await;

    let (tickets, messages, kinds, outbox_id, payload_id) = outcome.expect("the transaction");
    assert_eq!((tickets, messages), (1, 1));
    assert_eq!(kinds, ["ticket.created"]);
    assert_eq!(outbox_id, payload_id);
}

struct FailingMessages<'a>(PostgresSupportRepository<'a>);

impl SupportRepository for FailingMessages<'_> {
    async fn next_reference(&self) -> Result<TicketReference, CoreError> {
        self.0.next_reference().await
    }

    async fn owns_deployment(
        &self,
        organisation_id: OrganisationId,
        deployment: DeploymentId,
    ) -> Result<bool, CoreError> {
        self.0.owns_deployment(organisation_id, deployment).await
    }

    async fn insert_ticket(&self, ticket: &Ticket) -> Result<(), CoreError> {
        self.0.insert_ticket(ticket).await
    }

    async fn insert_message(&self, _message: &TicketMessage) -> Result<(), CoreError> {
        Err(CoreError::DatabaseError {
            message: "the message insert was made to fail".to_string(),
        })
    }

    async fn enqueue(
        &self,
        ticket: TicketId,
        message: Option<MessageId>,
        event: &SupportEvent,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.0.enqueue(ticket, message, event, at).await
    }

    async fn lock_ticket(
        &self,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<Option<Ticket>, CoreError> {
        self.0.lock_ticket(organisation_id, id).await
    }

    async fn messages(&self, id: TicketId) -> Result<Vec<TicketMessage>, CoreError> {
        self.0.messages(id).await
    }

    async fn set_status(
        &self,
        id: TicketId,
        status: TicketStatus,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.0.set_status(id, status, at).await
    }

    async fn list(
        &self,
        organisation_id: OrganisationId,
        command: &ListTicketsCommand,
    ) -> Result<TicketPage, CoreError> {
        self.0.list(organisation_id, command).await
    }

    async fn claim_due_events(
        &self,
        now: DateTime<Utc>,
        limit: usize,
        lease_until: DateTime<Utc>,
    ) -> Result<Vec<OutboxEntry>, CoreError> {
        self.0.claim_due_events(now, limit, lease_until).await
    }

    async fn mark_sent(&self, id: OutboxId, at: DateTime<Utc>) -> Result<(), CoreError> {
        self.0.mark_sent(id, at).await
    }

    async fn mark_failed(
        &self,
        id: OutboxId,
        attempts: i32,
        next_attempt_at: DateTime<Utc>,
        error: &str,
        give_up: bool,
    ) -> Result<(), CoreError> {
        self.0
            .mark_failed(id, attempts, next_attempt_at, error, give_up)
            .await
    }
}

#[tokio::test]
async fn nothing_remains_when_the_message_cannot_be_stored() {
    let (pool, _serial) = pool_or_skip!();

    let member = with_tx(&pool, map_err, async |tx| a_member(&tx).await)
        .await
        .expect("the setup");
    let organisation = member.organisation;

    let refused = with_tx(&pool, map_err, async |tx| {
        SupportServiceImpl::new(
            FailingMessages(PostgresSupportRepository::new(&tx)),
            AllowAll,
            PostgresUserRepository::new(&tx),
        )
        .create_ticket(member.identity.clone(), organisation, command())
        .await
    })
    .await;

    let left: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM support_tickets WHERE organisation_id = $1), \
                (SELECT count(*) FROM support_outbox o \
                   JOIN support_tickets t ON t.id = o.ticket_id WHERE t.organisation_id = $1)",
    )
    .bind(organisation.0)
    .fetch_one(&pool)
    .await
    .expect("the count");

    sqlx::query("DELETE FROM organisations WHERE id = $1")
        .bind(organisation.0)
        .execute(&pool)
        .await
        .expect("cleanup of the organisation");
    sqlx::query("DELETE FROM users WHERE email LIKE $1")
        .bind("%@support.test")
        .execute(&pool)
        .await
        .expect("cleanup of the user");

    assert!(refused.is_err());
    assert_eq!(left, (0, 0));
}

#[tokio::test]
async fn a_ticket_round_trips_with_its_scope_context_and_hints() {
    let (pool, _serial) = pool_or_skip!();
    let deployment = Cell::new(None);

    let thread = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let owned = a_deployment(&tx, &member, false).await?;
        deployment.set(Some(owned));
        let mut asked = command();
        asked.scope = Scope::Deployment(owned);
        asked.application = Some(Application::from_str("billing-ui").unwrap());
        asked.context = BoundedJson::try_from(json!({"health": {"ok": false}})).unwrap();
        asked.hints = BoundedJson::try_from(json!(["restart"])).unwrap();
        let service = service(&tx);
        let created = service
            .create_ticket(member.identity.clone(), member.organisation, asked)
            .await?;

        service
            .get_ticket(member.identity, member.organisation, created.ticket.id)
            .await
    })
    .await
    .expect("the transaction");

    assert_eq!(
        thread.ticket.scope,
        Scope::Deployment(deployment.get().unwrap())
    );
    assert_eq!(thread.ticket.application.unwrap().as_str(), "billing-ui");
    assert_eq!(
        thread.ticket.context.as_value(),
        &json!({"health": {"ok": false}})
    );
    assert_eq!(thread.ticket.hints.as_value(), &json!(["restart"]));
    assert_eq!(thread.ticket.requester.name, "Ada");
    assert_eq!(thread.messages.len(), 1);
    assert_eq!(thread.messages[0].author_kind, AuthorKind::Customer);
}

#[tokio::test]
async fn a_reply_and_a_resolution_add_events_in_order() {
    let (pool, _serial) = pool_or_skip!();

    let kinds = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let service = service(&tx);
        let ticket = service
            .create_ticket(member.identity.clone(), member.organisation, command())
            .await?
            .ticket;
        service
            .reply(
                member.identity.clone(),
                member.organisation,
                ticket.id,
                body("more"),
            )
            .await?;
        service
            .resolve(member.identity, member.organisation, ticket.id)
            .await?;

        outbox_kinds(&tx, ticket.id).await
    })
    .await
    .expect("the transaction");

    assert_eq!(
        kinds,
        ["ticket.created", "message.created", "ticket.status_changed"]
    );
}

#[tokio::test]
async fn a_deployment_of_another_organisation_or_a_deleted_one_is_not_found() {
    let (pool, _serial) = pool_or_skip!();

    let refusals = in_scratch_tx(&pool, map_err, async |tx| {
        let ours = a_member(&tx).await?;
        let theirs = a_member(&tx).await?;
        let foreign = a_deployment(&tx, &theirs, false).await?;
        let deleted = a_deployment(&tx, &ours, true).await?;
        let service = service(&tx);
        let mut results = Vec::new();

        for deployment in [foreign, deleted] {
            let mut asked = command();
            asked.scope = Scope::Deployment(deployment);
            results.push(
                service
                    .create_ticket(ours.identity.clone(), ours.organisation, asked)
                    .await
                    .map(|_| ()),
            );
        }

        Ok::<_, CoreError>(results)
    })
    .await
    .expect("the transaction");

    assert_eq!(refusals.len(), 2);
    for refused in refusals {
        assert!(matches!(
            refused.unwrap_err(),
            CoreError::DeploymentNotFound { .. }
        ));
    }
}

#[tokio::test]
async fn another_organisations_member_gets_not_found() {
    let (pool, _serial) = pool_or_skip!();

    let refusals = in_scratch_tx(&pool, map_err, async |tx| {
        let owner = a_member(&tx).await?;
        let stranger = a_member(&tx).await?;
        let service = service(&tx);
        let ticket = service
            .create_ticket(owner.identity, owner.organisation, command())
            .await?
            .ticket;
        let (who, org) = (stranger.identity, stranger.organisation);

        Ok::<_, CoreError>(vec![
            service
                .get_ticket(who.clone(), org, ticket.id)
                .await
                .map(|_| ()),
            service
                .reply(who.clone(), org, ticket.id, body("hi"))
                .await
                .map(|_| ()),
            service
                .resolve(who.clone(), org, ticket.id)
                .await
                .map(|_| ()),
            service.reopen(who, org, ticket.id).await.map(|_| ()),
        ])
    })
    .await
    .expect("the transaction");

    assert_eq!(refusals.len(), 4);
    for refused in refusals {
        assert!(matches!(
            support_error(refused.unwrap_err()),
            SupportError::NotFound { .. }
        ));
    }
}

#[tokio::test]
async fn the_status_rules_hold_against_the_database() {
    let (pool, _serial) = pool_or_skip!();

    let (reply, again, early, reopened, after) = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let (who, org) = (member.identity, member.organisation);
        let service = service(&tx);
        let ticket = service
            .create_ticket(who.clone(), org, command())
            .await?
            .ticket;

        let early = service.reopen(who.clone(), org, ticket.id).await;
        service.resolve(who.clone(), org, ticket.id).await?;
        let again = service.resolve(who.clone(), org, ticket.id).await;
        let reply = service
            .reply(who.clone(), org, ticket.id, body("late"))
            .await;
        let reopened = service.reopen(who.clone(), org, ticket.id).await?;
        let after = outbox_kinds(&tx, ticket.id).await?;

        Ok::<_, CoreError>((
            reply.map(|_| ()),
            again.map(|_| ()),
            early.map(|_| ()),
            reopened,
            after,
        ))
    })
    .await
    .expect("the transaction");

    assert!(matches!(
        support_error(reply.unwrap_err()),
        SupportError::TicketClosed { .. }
    ));
    assert!(matches!(
        support_error(again.unwrap_err()),
        SupportError::AlreadyDone { .. }
    ));
    assert!(matches!(
        support_error(early.unwrap_err()),
        SupportError::NotDone { .. }
    ));
    assert_eq!(reopened.status, TicketStatus::Open);
    assert_eq!(
        after,
        [
            "ticket.created",
            "ticket.status_changed",
            "ticket.status_changed"
        ]
    );
}

#[tokio::test]
async fn a_reply_turns_a_waiting_ticket_back_to_open() {
    let (pool, _serial) = pool_or_skip!();

    let status = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let (who, org) = (member.identity, member.organisation);
        let service = service(&tx);
        let ticket = service
            .create_ticket(who.clone(), org, command())
            .await?
            .ticket;
        force_status(&tx, ticket.id, "wait").await?;
        service
            .reply(who.clone(), org, ticket.id, body("back"))
            .await?;

        Ok::<_, CoreError>(service.get_ticket(who, org, ticket.id).await?.ticket)
    })
    .await
    .expect("the transaction");

    assert_eq!(status.status, TicketStatus::Open);
    assert!(status.updated_at > status.created_at);
}

#[tokio::test]
async fn references_follow_the_pattern_and_never_repeat() {
    let (pool, _serial) = pool_or_skip!();

    let references = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let service = service(&tx);
        let mut references = Vec::new();
        for _ in 0..3 {
            let ticket = service
                .create_ticket(member.identity.clone(), member.organisation, command())
                .await?
                .ticket;
            references.push(ticket.reference.as_str().to_string());
        }

        Ok::<_, CoreError>(references)
    })
    .await
    .expect("the transaction");

    for reference in &references {
        let digits = reference.strip_prefix("AUT-").expect("the prefix");
        assert!(digits.len() >= 6 && digits.bytes().all(|b| b.is_ascii_digit()));
    }
    let mut unique = references.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 3);
}

#[tokio::test]
async fn the_database_refuses_a_deployment_scope_without_a_deployment() {
    let (pool, _serial) = pool_or_skip!();

    let refused = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let mut guard = tx.lock().await;
        sqlx::query(
            "INSERT INTO support_tickets \
             (id, reference, organisation_id, requester_id, requester_name, scope, category, \
              severity, subject, created_at, updated_at) \
             VALUES ($1, 'AUT-999999', $2, $3, 'Ada', 'deployment', 'c', 'question', 's', \
                     now(), now())",
        )
        .bind(Uuid::new_v4())
        .bind(member.organisation.0)
        .bind(Uuid::new_v4())
        .execute(&mut ***guard)
        .await
        .map_err(map_err)
    })
    .await;

    assert!(refused.is_err());
}

#[test]
fn the_domain_refuses_a_deployment_scope_without_a_deployment_and_an_oversize_context() {
    assert!(Scope::parse("deployment", None).is_err());
    assert!(BoundedJson::try_from(json!("a".repeat(200_001))).is_err());
}

#[tokio::test]
async fn tickets_list_newest_update_first_and_page_by_cursor() {
    let (pool, _serial) = pool_or_skip!();

    let (first, second, other_organisation) = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let stranger = a_member(&tx).await?;
        let (who, org) = (member.identity, member.organisation);
        let service = service(&tx);
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(
                service
                    .create_ticket(who.clone(), org, command())
                    .await?
                    .ticket
                    .id,
            );
        }
        service
            .create_ticket(stranger.identity, stranger.organisation, command())
            .await?;
        service
            .reply(who.clone(), org, ids[0], body("bump"))
            .await?;

        let first = service
            .list_tickets(who.clone(), org, ListTicketsCommand::new(Some(2)))
            .await?;
        let cursor = first.next_cursor.clone().expect("a second page");
        let second = service
            .list_tickets(
                who,
                org,
                ListTicketsCommand::new(Some(2)).with_cursor(cursor),
            )
            .await?;
        let order = [ids[0], ids[2], ids[1]];

        Ok::<_, CoreError>((
            (
                first.tickets.iter().map(|t| t.id).collect::<Vec<_>>(),
                order,
            ),
            (
                second.tickets.iter().map(|t| t.id).collect::<Vec<_>>(),
                second.next_cursor,
            ),
            first.tickets.iter().any(|t| t.organisation_id != org),
        ))
    })
    .await
    .expect("the transaction");

    assert_eq!(first.0, [first.1[0], first.1[1]]);
    assert_eq!(second.0, [first.1[2]]);
    assert!(second.1.is_none());
    assert!(!other_organisation);
}

const BIG_BATCH: usize = 1_000;

async fn outbox_ids(tx: &SharedTx<'_>, ticket: TicketId) -> Result<Vec<OutboxId>, CoreError> {
    let mut guard = tx.lock().await;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM support_outbox WHERE ticket_id = $1 ORDER BY created_at, id",
    )
    .bind(ticket.0)
    .fetch_all(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(ids.into_iter().map(OutboxId).collect())
}

async fn claim_mine(
    tx: &SharedTx<'_>,
    mine: &[OutboxId],
    now: DateTime<Utc>,
) -> Result<Vec<OutboxId>, CoreError> {
    let lease = now + chrono::Duration::minutes(2);
    let claimed = PostgresSupportRepository::new(tx)
        .claim_due_events(now, BIG_BATCH, lease)
        .await?;

    Ok(claimed
        .into_iter()
        .map(|entry| entry.id)
        .filter(|id| mine.contains(id))
        .collect())
}

async fn next_attempt(tx: &SharedTx<'_>, id: OutboxId) -> Result<DateTime<Utc>, CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query_scalar("SELECT next_attempt_at FROM support_outbox WHERE id = $1")
        .bind(id.0)
        .fetch_one(&mut ***guard)
        .await
        .map_err(map_err)
}

#[tokio::test]
async fn only_due_events_are_claimed_and_a_claim_leases_them() {
    let (pool, _serial) = pool_or_skip!();

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let thread = service(&tx)
            .create_ticket(member.identity, member.organisation, command())
            .await?;
        let mine = outbox_ids(&tx, thread.ticket.id).await?;
        let now = (Utc::now() + chrono::Duration::seconds(1)).trunc_subsecs(6);

        let early = claim_mine(&tx, &mine, now - chrono::Duration::hours(1)).await?;
        let first = claim_mine(&tx, &mine, now).await?;
        let leased_until = next_attempt(&tx, mine[0]).await?;
        let again = claim_mine(&tx, &mine, now).await?;
        let after_lease = claim_mine(&tx, &mine, now + chrono::Duration::minutes(3)).await?;

        Ok((mine, early, first, leased_until, again, after_lease, now))
    })
    .await;

    let (mine, early, first, leased_until, again, after_lease, now) = outcome.expect("a claim");
    assert!(early.is_empty());
    assert_eq!(first, mine);
    assert_eq!(leased_until, now + chrono::Duration::minutes(2));
    assert!(again.is_empty());
    assert_eq!(after_lease, mine);
}

#[tokio::test]
async fn an_event_waits_for_the_earlier_pending_events_of_its_ticket() {
    let (pool, _serial) = pool_or_skip!();

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let svc = service(&tx);
        let thread = svc
            .create_ticket(member.identity.clone(), member.organisation, command())
            .await?;
        let id = thread.ticket.id;
        svc.reply(
            member.identity.clone(),
            member.organisation,
            id,
            body("more"),
        )
        .await?;
        svc.reply(member.identity, member.organisation, id, body("again"))
            .await?;
        let mine = outbox_ids(&tx, id).await?;
        let repo = PostgresSupportRepository::new(&tx);
        let now = (Utc::now() + chrono::Duration::seconds(1)).trunc_subsecs(6);
        let later = now + chrono::Duration::hours(1);

        let first = claim_mine(&tx, &mine, now).await?;
        let blocked = claim_mine(&tx, &mine, now + chrono::Duration::seconds(30)).await?;

        repo.mark_failed(mine[0], 1, later + chrono::Duration::days(1), "boom", false)
            .await?;
        let held_by_a_retry = claim_mine(&tx, &mine, later).await?;

        repo.mark_sent(mine[0], now).await?;
        let second = claim_mine(&tx, &mine, later).await?;

        repo.mark_failed(mine[1], 8, later, "gave up", true).await?;
        let third = claim_mine(&tx, &mine, later + chrono::Duration::minutes(3)).await?;

        Ok((mine, first, blocked, held_by_a_retry, second, third))
    })
    .await;

    let (mine, first, blocked, held_by_a_retry, second, third) = outcome.expect("a claim");
    assert_eq!(first, [mine[0]]);
    assert!(blocked.is_empty(), "the leased first event still blocks");
    assert!(held_by_a_retry.is_empty(), "a retry pending blocks");
    assert_eq!(second, [mine[1]]);
    assert_eq!(third, [mine[2]], "a given-up event does not block");
}

#[tokio::test]
async fn a_failure_is_recorded_and_a_give_up_is_final() {
    let (pool, _serial) = pool_or_skip!();

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let thread = service(&tx)
            .create_ticket(member.identity, member.organisation, command())
            .await?;
        let mine = outbox_ids(&tx, thread.ticket.id).await?;
        let repo = PostgresSupportRepository::new(&tx);
        let at = Utc::now();

        repo.mark_failed(mine[0], 2, at, "later", false).await?;
        let retry = row(&tx, mine[0]).await?;
        repo.mark_failed(mine[0], 8, at, "never", true).await?;
        let failed = row(&tx, mine[0]).await?;
        repo.mark_sent(mine[0], at).await?;
        let sent = row(&tx, mine[0]).await?;

        Ok((retry, failed, sent))
    })
    .await;

    let (retry, failed, sent) = outcome.expect("the writes");
    assert_eq!(retry, ("pending".into(), 2, Some("later".into()), false));
    assert_eq!(failed, ("failed".into(), 8, Some("never".into()), false));
    assert_eq!(sent, ("sent".into(), 8, None, true));
}

type OutboxRow = (String, i32, Option<String>, bool);

async fn row(tx: &SharedTx<'_>, id: OutboxId) -> Result<OutboxRow, CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query_as(
        "SELECT state, attempts, last_error, sent_at IS NOT NULL FROM support_outbox WHERE id = $1",
    )
    .bind(id.0)
    .fetch_one(&mut ***guard)
    .await
    .map_err(map_err)
}

#[tokio::test]
async fn two_workers_never_claim_the_same_event() {
    let (_single, _serial) = pool_or_skip!();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(3)
        .connect(&std::env::var("DATABASE_URL").expect("checked by pool()"))
        .await
        .expect("a pool");

    let (member, ticket, mine) = with_tx(&pool, map_err, async |tx| {
        let member = a_member(&tx).await?;
        let thread = service(&tx)
            .create_ticket(member.identity.clone(), member.organisation, command())
            .await?;
        let mine = outbox_ids(&tx, thread.ticket.id).await?;

        Ok((member, thread.ticket.id, mine))
    })
    .await
    .expect("seeded");
    let now = Utc::now() + chrono::Duration::seconds(1);

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, map_err, async |first| {
        let held = claim_mine(&first, &mine, now).await?;
        let rival = with_tx(&pool, map_err, async |second| {
            claim_mine(&second, &mine, now).await
        })
        .await?;

        Ok((held, rival))
    })
    .await;

    let cleanup: Result<(), CoreError> = with_tx(&pool, map_err, async |tx| {
        let mut guard = tx.lock().await;
        for (sql, target) in [
            ("DELETE FROM support_tickets WHERE id = $1", ticket.0),
            (
                "DELETE FROM organisations WHERE id = $1",
                member.organisation.0,
            ),
            ("DELETE FROM users WHERE id = $1", member.user),
        ] {
            sqlx::query(sql)
                .bind(target)
                .execute(&mut ***guard)
                .await
                .map_err(map_err)?;
        }
        Ok(())
    })
    .await;
    cleanup.expect("cleanup");

    let (held, rival) = outcome.expect("both claims");
    assert_eq!(held, mine);
    assert!(rival.is_empty());
}
