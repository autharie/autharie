use chrono::{DateTime, Utc};
use std::str::FromStr;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    incidents::IncidentId,
    oncall::{
        links::OperatorSubject,
        paging::{
            AnnouncedShift, Page, PageId, PageLevel, PageReason,
            ports::{PageRepository, Unpaged},
        },
    },
    signals::SignalId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

fn failed(what: &str, e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to {what}: {e}"),
    }
}

fn corrupt(what: &str) -> CoreError {
    CoreError::InternalError(format!("on-call page row is inconsistent: {what}"))
}

fn subject(raw: &str) -> Result<OperatorSubject, CoreError> {
    OperatorSubject::from_str(raw).map_err(|_| corrupt("subject"))
}

struct PageRow {
    id: Uuid,
    incident_id: Option<Uuid>,
    signal_id: Option<Uuid>,
    level: i16,
    targets: Vec<String>,
    created_at: DateTime<Utc>,
    escalate_at: Option<DateTime<Utc>>,
    acknowledged_at: Option<DateTime<Utc>>,
    acknowledged_by: Option<String>,
}

impl PageRow {
    fn into_page(self) -> Result<Page, CoreError> {
        let reason = match (self.incident_id, self.signal_id) {
            (Some(id), None) => PageReason::Incident(IncidentId(id)),
            (None, Some(id)) => PageReason::Signal(SignalId(id)),
            _ => return Err(corrupt("reason")),
        };
        Ok(Page {
            id: PageId(self.id),
            reason,
            level: PageLevel::try_from(self.level)?,
            targets: self
                .targets
                .iter()
                .map(|raw| subject(raw))
                .collect::<Result<_, _>>()?,
            created_at: self.created_at,
            escalate_at: self.escalate_at,
            acknowledged_at: self.acknowledged_at,
            acknowledged_by: self.acknowledged_by.as_deref().map(subject).transpose()?,
        })
    }
}

fn reason_columns(reason: PageReason) -> (Option<Uuid>, Option<Uuid>) {
    match reason {
        PageReason::Incident(id) => (Some(id.0), None),
        PageReason::Signal(id) => (None, Some(id.0)),
    }
}

fn names(subjects: &[OperatorSubject]) -> Vec<String> {
    subjects
        .iter()
        .map(|subject| subject.as_str().to_string())
        .collect()
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = OncallPage, backend = Postgres)]
pub struct PostgresOncallPageRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresOncallPageRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl PageRepository for PostgresOncallPageRepository<'_> {
    async fn insert(&self, page: &Page) -> Result<bool, CoreError> {
        let (incident_id, signal_id) = reason_columns(page.reason);
        let mut tx = self.tx.lock().await;
        let inserted = sqlx::query!(
            r#"
            INSERT INTO oncall_pages (
                id, incident_id, signal_id, level, targets, created_at, escalate_at,
                acknowledged_at, acknowledged_by
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            ON CONFLICT DO NOTHING
            "#,
            page.id.0,
            incident_id,
            signal_id,
            i16::from(page.level.get()),
            &names(&page.targets),
            page.created_at,
            page.escalate_at,
            page.acknowledged_at,
            page.acknowledged_by.as_ref().map(OperatorSubject::as_str),
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("insert a page", e))?;
        Ok(inserted.rows_affected() == 1)
    }

    async fn find_for_update(&self, id: PageId) -> Result<Option<Page>, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_as!(
            PageRow,
            r#"
            SELECT id, incident_id, signal_id, level, targets AS "targets!", created_at,
                   escalate_at, acknowledged_at, acknowledged_by
            FROM oncall_pages
            WHERE id = $1
            FOR UPDATE
            "#,
            id.0,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("lock a page", e))?
        .map(PageRow::into_page)
        .transpose()
    }

    async fn find_open_for_update(&self, reason: PageReason) -> Result<Option<Page>, CoreError> {
        let (incident_id, signal_id) = reason_columns(reason);
        let mut tx = self.tx.lock().await;
        sqlx::query_as!(
            PageRow,
            r#"
            SELECT id, incident_id, signal_id, level, targets AS "targets!", created_at,
                   escalate_at, acknowledged_at, acknowledged_by
            FROM oncall_pages
            WHERE (incident_id = $1 OR signal_id = $2) AND acknowledged_at IS NULL
            FOR UPDATE
            "#,
            incident_id,
            signal_id,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("lock the page of a reason", e))?
        .map(PageRow::into_page)
        .transpose()
    }

    async fn save(&self, page: &Page) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            UPDATE oncall_pages
            SET level = $2, targets = $3, escalate_at = $4, acknowledged_at = $5,
                acknowledged_by = $6
            WHERE id = $1
            "#,
            page.id.0,
            i16::from(page.level.get()),
            &names(&page.targets),
            page.escalate_at,
            page.acknowledged_at,
            page.acknowledged_by.as_ref().map(OperatorSubject::as_str),
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("save a page", e))?;
        Ok(())
    }

    async fn unpaged(&self, since: DateTime<Utc>, limit: usize) -> Result<Unpaged, CoreError> {
        let mut tx = self.tx.lock().await;
        let incidents = sqlx::query_scalar!(
            r#"
            SELECT i.id AS "id!"
            FROM incidents i
            WHERE i.state = 'open'
              AND i.opened_at >= $1
              AND NOT EXISTS (SELECT 1 FROM oncall_pages p WHERE p.incident_id = i.id)
            ORDER BY i.opened_at, i.id
            LIMIT $2
            "#,
            since,
            limit as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list the incidents without a page", e))?;

        let signals = sqlx::query_scalar!(
            r#"
            SELECT s.id AS "id!"
            FROM signals s
            WHERE s.closed_at IS NULL
              AND s.opened_at >= $1
              AND NOT EXISTS (SELECT 1 FROM oncall_pages p WHERE p.signal_id = s.id)
              AND NOT EXISTS (SELECT 1 FROM incident_signals x WHERE x.signal_id = s.id)
            ORDER BY s.opened_at, s.id
            LIMIT $2
            "#,
            since,
            limit as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list the signals without a page", e))?;

        Ok(Unpaged {
            incidents: incidents.into_iter().map(IncidentId).collect(),
            signals: signals.into_iter().map(SignalId).collect(),
        })
    }

    async fn due(&self, now: DateTime<Utc>, limit: usize) -> Result<Vec<PageId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let ids = sqlx::query_scalar!(
            r#"
            SELECT id AS "id!"
            FROM oncall_pages
            WHERE acknowledged_at IS NULL AND escalate_at <= $1
            ORDER BY escalate_at, id
            LIMIT $2
            "#,
            now,
            limit as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list the pages to escalate", e))?;
        Ok(ids.into_iter().map(PageId).collect())
    }

    async fn settled(&self, limit: usize) -> Result<Vec<PageId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let ids = sqlx::query_scalar!(
            r#"
            SELECT p.id AS "id!"
            FROM oncall_pages p
            WHERE p.acknowledged_at IS NULL
              AND (
                EXISTS (
                    SELECT 1 FROM incidents i
                    WHERE i.id = p.incident_id AND i.state = 'resolved'
                )
                OR EXISTS (
                    SELECT 1 FROM signals s
                    WHERE s.id = p.signal_id
                      AND (
                        s.closed_at IS NOT NULL
                        OR EXISTS (SELECT 1 FROM incident_signals x WHERE x.signal_id = s.id)
                      )
                )
              )
            ORDER BY p.created_at, p.id
            LIMIT $1
            "#,
            limit as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list the settled pages", e))?;
        Ok(ids.into_iter().map(PageId).collect())
    }

    async fn quiet_sev3(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<IncidentId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let ids = sqlx::query_scalar!(
            r#"
            SELECT i.id AS "id!"
            FROM incidents i
            WHERE i.severity = 'sev3'
              AND i.state <> 'resolved'
              AND i.opened_at >= $1
              AND i.opened_at < $2
              AND NOT EXISTS (SELECT 1 FROM oncall_pages p WHERE p.incident_id = i.id)
            ORDER BY i.opened_at, i.id
            LIMIT $3
            "#,
            from,
            to,
            limit as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list the quiet incidents", e))?;
        Ok(ids.into_iter().map(IncidentId).collect())
    }

    async fn last_handover(&self) -> Result<Option<AnnouncedShift>, CoreError> {
        let mut tx = self.tx.lock().await;
        let row = sqlx::query!(
            r#"
            SELECT shift_starts_at, primary_subject, secondary_subject, shift_ends_at
            FROM oncall_handover
            "#
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("read the last handover", e))?;

        row.map(|row| {
            Ok(AnnouncedShift {
                shift_starts_at: row.shift_starts_at,
                primary: subject(&row.primary_subject)?,
                secondary: row.secondary_subject.as_deref().map(subject).transpose()?,
                shift_ends_at: row.shift_ends_at,
            })
        })
        .transpose()
    }

    async fn save_handover(
        &self,
        shift: &AnnouncedShift,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO oncall_handover (
                id, shift_starts_at, primary_subject, secondary_subject, shift_ends_at,
                announced_at
            )
            VALUES (TRUE, $1, $2, $3, $4, $5)
            ON CONFLICT (id) DO UPDATE SET
                shift_starts_at = EXCLUDED.shift_starts_at,
                primary_subject = EXCLUDED.primary_subject,
                secondary_subject = EXCLUDED.secondary_subject,
                shift_ends_at = EXCLUDED.shift_ends_at,
                announced_at = EXCLUDED.announced_at
            "#,
            shift.shift_starts_at,
            shift.primary.as_str(),
            shift.secondary.as_ref().map(OperatorSubject::as_str),
            shift.shift_ends_at,
            at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("save the last handover", e))?;
        Ok(())
    }
}
