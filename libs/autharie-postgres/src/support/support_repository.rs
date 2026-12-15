use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::FromRow;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    deployments::DeploymentId,
    organisation::OrganisationId,
    support::{
        Application, BoundedJson, Category, EventKind, MessageBody, MessageId, OutboxEntry,
        OutboxId, Requester, Scope, Subject, SupportError, SupportEvent, Ticket, TicketCursor,
        TicketId, TicketMessage, TicketPage, TicketReference, TicketStatus,
        commands::ListTicketsCommand, ports::SupportRepository,
    },
    user::UserId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

#[derive(FromRow)]
struct TicketRow {
    id: Uuid,
    reference: String,
    organisation_id: Uuid,
    requester_id: Uuid,
    requester_name: String,
    scope: String,
    deployment_id: Option<Uuid>,
    category: String,
    severity: String,
    subject: String,
    status: String,
    application: Option<String>,
    context: Value,
    hints: Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl TicketRow {
    fn into_ticket(self) -> Result<Ticket, CoreError> {
        let id = self.id;
        let stored = |e: SupportError| {
            CoreError::InternalError(format!("stored ticket {id} is invalid: {e}"))
        };

        Ok(Ticket {
            id: TicketId(self.id),
            reference: TicketReference::try_from(self.reference).map_err(stored)?,
            organisation_id: OrganisationId(self.organisation_id),
            requester: Requester {
                id: UserId(self.requester_id),
                name: self.requester_name,
            },
            scope: Scope::parse(&self.scope, self.deployment_id.map(DeploymentId))
                .map_err(stored)?,
            category: Category::try_from(self.category).map_err(stored)?,
            severity: self.severity.parse().map_err(stored)?,
            subject: Subject::try_from(self.subject).map_err(stored)?,
            status: self.status.parse().map_err(stored)?,
            application: self
                .application
                .map(Application::try_from)
                .transpose()
                .map_err(stored)?,
            context: BoundedJson::try_from(self.context).map_err(stored)?,
            hints: BoundedJson::try_from(self.hints).map_err(stored)?,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[derive(FromRow)]
struct MessageRow {
    id: Uuid,
    ticket_id: Uuid,
    author_kind: String,
    author_name: String,
    body: String,
    triage: Option<Value>,
    created_at: DateTime<Utc>,
}

impl MessageRow {
    fn into_message(self) -> Result<TicketMessage, CoreError> {
        let id = self.id;
        let stored = |e: SupportError| {
            CoreError::InternalError(format!("stored ticket message {id} is invalid: {e}"))
        };

        Ok(TicketMessage {
            id: MessageId(self.id),
            ticket_id: TicketId(self.ticket_id),
            author_kind: self.author_kind.parse().map_err(stored)?,
            author_name: self.author_name,
            body: MessageBody::try_from(self.body).map_err(stored)?,
            triage: self.triage,
            created_at: self.created_at,
        })
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = Support, backend = Postgres)]
pub struct PostgresSupportRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresSupportRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

fn database_error(action: &'static str) -> impl Fn(sqlx::Error) -> CoreError {
    move |e| CoreError::DatabaseError {
        message: format!("Failed to {action}: {e}"),
    }
}

fn parse_cursor(cursor: Option<&TicketCursor>) -> Result<Option<(DateTime<Utc>, Uuid)>, CoreError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    let invalid = || SupportError::Invalid {
        field: "cursor",
        reason: "is not a cursor this API issued".to_string(),
    };

    let (timestamp, id) = cursor.0.split_once('|').ok_or_else(invalid)?;
    let at = DateTime::parse_from_rfc3339(timestamp)
        .map_err(|_| invalid())?
        .with_timezone(&Utc);
    let id = Uuid::parse_str(id).map_err(|_| invalid())?;

    Ok(Some((at, id)))
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl SupportRepository for PostgresSupportRepository<'_> {
    async fn next_reference(&self) -> Result<TicketReference, CoreError> {
        let mut tx = self.tx.lock().await;
        let row = sqlx::query!(
            r#"SELECT 'AUT-' || lpad(nextval('support_ticket_seq')::text, 6, '0') AS "reference!""#
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(database_error("allocate a ticket reference"))?;

        Ok(TicketReference::try_from(row.reference)?)
    }

    async fn owns_deployment(
        &self,
        organisation_id: OrganisationId,
        deployment: DeploymentId,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let row = sqlx::query!(
            r#"
            SELECT EXISTS (
                SELECT 1 FROM deployments
                WHERE id = $1 AND organisation_id = $2 AND deleted_at IS NULL
            ) AS "owned!"
            "#,
            deployment.0,
            organisation_id.0,
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(database_error("look the deployment up"))?;

        Ok(row.owned)
    }

    async fn insert_ticket(&self, ticket: &Ticket) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO support_tickets
                (id, reference, organisation_id, requester_id, requester_name, scope,
                 deployment_id, category, severity, subject, status, application,
                 context, hints, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
            "#,
            ticket.id.0,
            ticket.reference.as_str(),
            ticket.organisation_id.0,
            ticket.requester.id.0,
            ticket.requester.name,
            ticket.scope.as_str(),
            ticket.scope.deployment().map(|id| id.0),
            ticket.category.as_str(),
            ticket.severity.as_str(),
            ticket.subject.as_str(),
            ticket.status.as_str(),
            ticket.application.as_ref().map(Application::as_str),
            ticket.context.as_value(),
            ticket.hints.as_value(),
            ticket.created_at,
            ticket.updated_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("insert the ticket"))?;

        Ok(())
    }

    async fn insert_message(&self, message: &TicketMessage) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO support_messages
                (id, ticket_id, author_kind, author_name, body, triage, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            "#,
            message.id.0,
            message.ticket_id.0,
            message.author_kind.as_str(),
            message.author_name,
            message.body.as_str(),
            message.triage.as_ref(),
            message.created_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("insert the ticket message"))?;

        Ok(())
    }

    async fn enqueue(
        &self,
        ticket: TicketId,
        message: Option<MessageId>,
        event: &SupportEvent,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO support_outbox
                (id, ticket_id, message_id, event, payload, next_attempt_at, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, $6)
            "#,
            event.id.0,
            ticket.0,
            message.map(|id| id.0),
            event.kind.as_str(),
            event.payload,
            at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("queue the support event"))?;

        Ok(())
    }

    async fn lock_ticket(
        &self,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<Option<Ticket>, CoreError> {
        let mut tx = self.tx.lock().await;
        let row = sqlx::query_as!(
            TicketRow,
            r#"
            SELECT id, reference, organisation_id, requester_id, requester_name, scope,
                   deployment_id, category, severity, subject, status, application,
                   context, hints, created_at, updated_at
            FROM support_tickets
            WHERE id = $1 AND organisation_id = $2
            FOR UPDATE
            "#,
            id.0,
            organisation_id.0
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(database_error("read the ticket"))?;

        row.map(TicketRow::into_ticket).transpose()
    }

    async fn messages(&self, id: TicketId) -> Result<Vec<TicketMessage>, CoreError> {
        let mut tx = self.tx.lock().await;
        let rows = sqlx::query_as!(
            MessageRow,
            r#"
            SELECT id, ticket_id, author_kind, author_name, body, triage, created_at
            FROM support_messages
            WHERE ticket_id = $1
            ORDER BY created_at, id
            "#,
            id.0
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error("read the ticket messages"))?;

        rows.into_iter().map(MessageRow::into_message).collect()
    }

    async fn set_status(
        &self,
        id: TicketId,
        status: TicketStatus,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            "UPDATE support_tickets SET status = $2, updated_at = $3 WHERE id = $1",
            id.0,
            status.as_str(),
            at
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("update the ticket"))?;

        Ok(())
    }

    async fn list(
        &self,
        organisation_id: OrganisationId,
        command: &ListTicketsCommand,
    ) -> Result<TicketPage, CoreError> {
        let after = parse_cursor(command.cursor.as_ref())?;
        let limit = command.limit;
        let mut rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                TicketRow,
                r#"
                SELECT id, reference, organisation_id, requester_id, requester_name, scope,
                       deployment_id, category, severity, subject, status, application,
                       context, hints, created_at, updated_at
                FROM support_tickets
                WHERE organisation_id = $1
                  AND ($2::timestamptz IS NULL OR (updated_at, id) < ($2, $3::uuid))
                ORDER BY updated_at DESC, id DESC
                LIMIT $4
                "#,
                organisation_id.0,
                after.map(|(at, _)| at),
                after.map(|(_, id)| id),
                limit as i64 + 1
            )
            .fetch_all(&mut ***tx)
            .await
            .map_err(database_error("list the tickets"))?
        };

        let more = rows.len() > limit;
        rows.truncate(limit);

        let tickets = rows
            .into_iter()
            .map(TicketRow::into_ticket)
            .collect::<Result<Vec<_>, _>>()?;

        let next_cursor = match tickets.last() {
            Some(last) if more => Some(TicketCursor::new(format!(
                "{}|{}",
                last.updated_at.to_rfc3339(),
                last.id.0
            ))),
            _ => None,
        };

        Ok(TicketPage {
            tickets,
            next_cursor,
        })
    }

    async fn claim_due_events(
        &self,
        now: DateTime<Utc>,
        limit: usize,
        lease_until: DateTime<Utc>,
    ) -> Result<Vec<OutboxEntry>, CoreError> {
        let mut rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                WITH due AS (
                    SELECT o.id
                    FROM support_outbox o
                    WHERE o.state = 'pending'
                      AND o.next_attempt_at <= $1
                      AND NOT EXISTS (
                          SELECT 1 FROM support_outbox earlier
                          WHERE earlier.ticket_id = o.ticket_id
                            AND earlier.state = 'pending'
                            AND (earlier.created_at, earlier.id) < (o.created_at, o.id)
                      )
                    ORDER BY o.created_at, o.id
                    LIMIT $2
                    FOR UPDATE OF o SKIP LOCKED
                )
                UPDATE support_outbox
                SET next_attempt_at = $3
                FROM due
                WHERE support_outbox.id = due.id
                RETURNING support_outbox.id AS "id!", event AS "event!", payload AS "payload!",
                          attempts AS "attempts!", created_at AS "created_at!"
                "#,
                now,
                limit as i64,
                lease_until,
            )
            .fetch_all(&mut ***tx)
            .await
            .map_err(database_error("claim the support events"))?
        };

        rows.sort_by_key(|row| (row.created_at, row.id));

        rows.into_iter()
            .map(|row| {
                let kind = row.event.parse::<EventKind>().map_err(|e| {
                    CoreError::InternalError(format!(
                        "stored support event {} is invalid: {e}",
                        row.id
                    ))
                })?;

                Ok(OutboxEntry {
                    id: OutboxId(row.id),
                    kind,
                    payload: row.payload,
                    attempts: row.attempts,
                })
            })
            .collect()
    }

    async fn mark_sent(&self, id: OutboxId, at: DateTime<Utc>) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            "UPDATE support_outbox SET state = 'sent', sent_at = $2, last_error = NULL WHERE id = $1",
            id.0,
            at
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("mark the support event sent"))?;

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
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            UPDATE support_outbox
            SET attempts = $2,
                next_attempt_at = $3,
                last_error = $4,
                state = CASE WHEN $5 THEN 'failed' ELSE 'pending' END
            WHERE id = $1
            "#,
            id.0,
            attempts,
            next_attempt_at,
            error,
            give_up
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("record the support event failure"))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_cursor_means_the_first_page() {
        assert_eq!(parse_cursor(None).unwrap(), None);
    }

    #[test]
    fn a_cursor_round_trips() {
        let cursor =
            TicketCursor::new("2026-01-01T00:00:00+00:00|aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");

        let (at, id) = parse_cursor(Some(&cursor)).unwrap().unwrap();

        assert_eq!(at.to_rfc3339(), "2026-01-01T00:00:00+00:00");
        assert_eq!(id.to_string(), "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    }

    #[test]
    fn a_malformed_cursor_is_a_bound_violation_naming_the_field() {
        for value in [
            "bad",
            "not-a-time|aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "2026-01-01T00:00:00Z|not-a-uuid",
        ] {
            let refused = parse_cursor(Some(&TicketCursor::new(value))).unwrap_err();

            assert!(matches!(
                refused,
                CoreError::Support(SupportError::Invalid {
                    field: "cursor",
                    ..
                })
            ));
        }
    }
}
