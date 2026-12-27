use std::collections::HashMap;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    dataplane::value_objects::DataPlaneId,
    deployments::DeploymentId,
    incidents::{
        DiscordRefs, Incident, IncidentId, IncidentLinks, IncidentNumber, IncidentState,
        IncidentText, IncidentTitle, NewIncident, NoteSource, Severity, TimelineEntry,
        TimelineEntryId, TimelineKind,
        ports::{IncidentFilter, IncidentPage, IncidentRepository},
        postmortem::PostmortemUrl,
    },
    oncall::links::OperatorSubject,
    signals::{SignalId, SignalSubject},
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

struct IncidentRow {
    id: Uuid,
    number: i64,
    title: String,
    description: Option<String>,
    severity: String,
    state: String,
    responsible: Option<String>,
    subject_kind: Option<String>,
    subject_dataplane_id: Option<Uuid>,
    subject_deployment_id: Option<Uuid>,
    subject_action_id: Option<Uuid>,
    opened_at: DateTime<Utc>,
    acknowledged_at: Option<DateTime<Utc>>,
    resolved_at: Option<DateTime<Utc>>,
    resolution: Option<String>,
    follows: Option<Uuid>,
}

struct TimelineRow {
    id: Uuid,
    incident_id: Uuid,
    at: DateTime<Utc>,
    actor: Option<String>,
    kind: String,
    text: String,
    source_author: Option<String>,
    source_written_at: Option<DateTime<Utc>>,
}

fn failed(what: &str, e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to {what}: {e}"),
    }
}

fn corrupt(what: &str) -> CoreError {
    CoreError::InternalError(format!("incident row is inconsistent: {what}"))
}

fn subject_from_row(row: &IncidentRow) -> Result<Option<SignalSubject>, CoreError> {
    match (
        row.subject_kind.as_deref(),
        row.subject_dataplane_id,
        row.subject_deployment_id,
        row.subject_action_id,
    ) {
        (None, None, None, None) => Ok(None),
        (Some("dataplane"), Some(id), None, None) => Ok(Some(SignalSubject::Dataplane {
            id: DataPlaneId(id),
        })),
        (Some("deployment"), None, Some(id), None) => Ok(Some(SignalSubject::Deployment {
            id: DeploymentId(id),
        })),
        (Some("action"), None, None, Some(id)) => Ok(Some(SignalSubject::Action { id })),
        _ => Err(corrupt("subject")),
    }
}

fn subject_to_row(
    subject: Option<&SignalSubject>,
) -> (
    Option<&'static str>,
    Option<Uuid>,
    Option<Uuid>,
    Option<Uuid>,
) {
    match subject {
        None => (None, None, None, None),
        Some(SignalSubject::Dataplane { id }) => (Some("dataplane"), Some(id.0), None, None),
        Some(SignalSubject::Deployment { id }) => (Some("deployment"), None, Some(id.0), None),
        Some(SignalSubject::Action { id }) => (Some("action"), None, None, Some(*id)),
    }
}

impl IncidentRow {
    fn into_incident(self, signals: Vec<SignalId>) -> Result<Incident, CoreError> {
        let subject = subject_from_row(&self)?;
        Ok(Incident {
            id: IncidentId(self.id),
            number: IncidentNumber(self.number),
            title: IncidentTitle::from_str(self.title.as_str())?,
            description: self
                .description
                .as_deref()
                .map(IncidentText::from_str)
                .transpose()?,
            severity: self.severity.parse::<Severity>()?,
            state: self.state.parse::<IncidentState>()?,
            responsible: self
                .responsible
                .as_deref()
                .map(OperatorSubject::from_str)
                .transpose()?,
            subject,
            signals,
            opened_at: self.opened_at,
            acknowledged_at: self.acknowledged_at,
            resolved_at: self.resolved_at,
            resolution: self
                .resolution
                .as_deref()
                .map(IncidentText::from_str)
                .transpose()?,
            follows: self.follows.map(IncidentId),
        })
    }
}

impl TimelineRow {
    fn into_entry(self) -> Result<TimelineEntry, CoreError> {
        let source = match (self.source_author, self.source_written_at) {
            (Some(author), Some(written_at)) => Some(NoteSource::new(&author, written_at)?),
            (None, None) => None,
            _ => return Err(corrupt("note source")),
        };
        Ok(TimelineEntry {
            id: TimelineEntryId(self.id),
            incident_id: IncidentId(self.incident_id),
            at: self.at,
            actor: self
                .actor
                .as_deref()
                .map(OperatorSubject::from_str)
                .transpose()?,
            kind: self.kind.parse::<TimelineKind>()?,
            text: self.text,
            source,
        })
    }
}

async fn hydrate(
    conn: &mut PgConnection,
    rows: Vec<IncidentRow>,
) -> Result<Vec<Incident>, CoreError> {
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let attached = sqlx::query!(
        r#"
        SELECT incident_id, signal_id
        FROM incident_signals
        WHERE incident_id = ANY($1)
        ORDER BY attached_at, signal_id
        "#,
        &ids,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| failed("read incident signals", e))?;

    let mut by_incident: HashMap<Uuid, Vec<SignalId>> = HashMap::new();
    for link in attached {
        by_incident
            .entry(link.incident_id)
            .or_default()
            .push(SignalId(link.signal_id));
    }

    rows.into_iter()
        .map(|row| {
            let signals = by_incident.remove(&row.id).unwrap_or_default();
            row.into_incident(signals)
        })
        .collect()
}

fn states_of(filter: IncidentFilter) -> Vec<String> {
    let states: &[&str] = match filter {
        IncidentFilter::Open => &["open", "acknowledged"],
        IncidentFilter::Resolved => &["resolved"],
        IncidentFilter::All => &["open", "acknowledged", "resolved"],
    };
    states.iter().map(|state| (*state).to_string()).collect()
}

fn parse_cursor(raw: &str) -> Result<(DateTime<Utc>, Uuid), CoreError> {
    raw.split_once('|')
        .and_then(|(at, id)| Some((at.parse::<DateTime<Utc>>().ok()?, id.parse::<Uuid>().ok()?)))
        .ok_or_else(|| CoreError::InvalidIncident {
            reason: "the cursor is not one this API issued".to_string(),
        })
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = Incident, backend = Postgres)]
pub struct PostgresIncidentRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresIncidentRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl IncidentRepository for PostgresIncidentRepository<'_> {
    async fn insert(&self, incident: &NewIncident) -> Result<IncidentNumber, CoreError> {
        let mut tx = self.tx.lock().await;
        let (kind, dataplane, deployment, action) = subject_to_row(incident.subject.as_ref());

        let number = sqlx::query_scalar!(
            r#"
            INSERT INTO incidents (
                id, title, description, severity, state,
                subject_kind, subject_dataplane_id, subject_deployment_id, subject_action_id,
                opened_at, follows
            )
            VALUES ($1, $2, $3, $4, 'open', $5, $6, $7, $8, $9, $10)
            RETURNING number AS "number!"
            "#,
            incident.id.0,
            incident.title.as_str(),
            incident.description.as_ref().map(IncidentText::as_str),
            incident.severity.as_str(),
            kind,
            dataplane,
            deployment,
            action,
            incident.opened_at,
            incident.follows.map(|id| id.0),
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(|e| failed("open an incident", e))?;

        let signals: Vec<Uuid> = incident.signals.iter().map(|signal| signal.0).collect();
        sqlx::query!(
            r#"
            INSERT INTO incident_signals (incident_id, signal_id, attached_at)
            SELECT $1::uuid, UNNEST($2::uuid[]), $3::timestamptz
            ON CONFLICT DO NOTHING
            "#,
            incident.id.0,
            &signals,
            incident.opened_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("attach the signals of an incident", e))?;

        Ok(IncidentNumber(number))
    }

    async fn find(&self, id: IncidentId) -> Result<Option<Incident>, CoreError> {
        let mut tx = self.tx.lock().await;

        let row = sqlx::query_as!(
            IncidentRow,
            r#"
            SELECT id, number AS "number!", title, description, severity, state, responsible,
                   subject_kind, subject_dataplane_id, subject_deployment_id, subject_action_id,
                   opened_at, acknowledged_at, resolved_at, resolution, follows
            FROM incidents
            WHERE id = $1
            "#,
            id.0,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("read an incident", e))?;

        match row {
            Some(row) => Ok(hydrate(&mut tx, vec![row]).await?.pop()),
            None => Ok(None),
        }
    }

    async fn find_for_update(&self, id: IncidentId) -> Result<Option<Incident>, CoreError> {
        let mut tx = self.tx.lock().await;

        let row = sqlx::query_as!(
            IncidentRow,
            r#"
            SELECT id, number AS "number!", title, description, severity, state, responsible,
                   subject_kind, subject_dataplane_id, subject_deployment_id, subject_action_id,
                   opened_at, acknowledged_at, resolved_at, resolution, follows
            FROM incidents
            WHERE id = $1
            FOR UPDATE
            "#,
            id.0,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("lock an incident", e))?;

        match row {
            Some(row) => Ok(hydrate(&mut tx, vec![row]).await?.pop()),
            None => Ok(None),
        }
    }

    async fn save(&self, incident: &Incident) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            r#"
            UPDATE incidents
            SET severity = $2,
                state = $3,
                responsible = $4,
                acknowledged_at = $5,
                resolved_at = $6,
                resolution = $7
            WHERE id = $1
            "#,
            incident.id.0,
            incident.severity.as_str(),
            incident.state.as_str(),
            incident.responsible.as_ref().map(OperatorSubject::as_str),
            incident.acknowledged_at,
            incident.resolved_at,
            incident.resolution.as_ref().map(IncidentText::as_str),
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("save an incident", e))?;

        Ok(())
    }

    async fn attach_signal(
        &self,
        incident: IncidentId,
        signal: SignalId,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            r#"
            INSERT INTO incident_signals (incident_id, signal_id, attached_at)
            VALUES ($1, $2, $3)
            ON CONFLICT DO NOTHING
            "#,
            incident.0,
            signal.0,
            at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("attach a signal", e))?;

        Ok(())
    }

    async fn recent_open(&self, limit: usize) -> Result<Vec<Incident>, CoreError> {
        let mut tx = self.tx.lock().await;

        let rows = sqlx::query_as!(
            IncidentRow,
            r#"
            SELECT id, number AS "number!", title, description, severity, state, responsible,
                   subject_kind, subject_dataplane_id, subject_deployment_id, subject_action_id,
                   opened_at, acknowledged_at, resolved_at, resolution, follows
            FROM incidents
            WHERE state <> 'resolved'
            ORDER BY opened_at DESC, id DESC
            LIMIT $1
            "#,
            limit as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list open incidents", e))?;

        hydrate(&mut tx, rows).await
    }

    async fn mark_postmortem_published(
        &self,
        incident: IncidentId,
        url: Option<PostmortemUrl>,
        at: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;

        let marked = sqlx::query!(
            r#"
            UPDATE incidents
            SET postmortem_published_at = $2,
                postmortem_url = $3
            WHERE id = $1
              AND state = 'resolved'
              AND postmortem_published_at IS NULL
            "#,
            incident.0,
            at,
            url.as_ref().map(PostmortemUrl::as_str),
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("publish a post-mortem", e))?;

        Ok(marked.rows_affected() == 1)
    }

    async fn postmortems_due(
        &self,
        resolved_since: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<Incident>, CoreError> {
        let mut tx = self.tx.lock().await;

        let rows = sqlx::query_as!(
            IncidentRow,
            r#"
            SELECT id, number AS "number!", title, description, severity, state, responsible,
                   subject_kind, subject_dataplane_id, subject_deployment_id, subject_action_id,
                   opened_at, acknowledged_at, resolved_at, resolution, follows
            FROM incidents
            WHERE state = 'resolved'
              AND severity = 'sev1'
              AND postmortem_published_at IS NULL
              AND resolved_at >= $1
            ORDER BY resolved_at DESC, id DESC
            LIMIT $2
            "#,
            resolved_since,
            limit as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list the post-mortems still due", e))?;

        hydrate(&mut tx, rows).await
    }

    async fn list(
        &self,
        filter: IncidentFilter,
        limit: usize,
        cursor: Option<String>,
    ) -> Result<IncidentPage, CoreError> {
        let mut tx = self.tx.lock().await;
        let after = cursor.as_deref().map(parse_cursor).transpose()?;

        let mut rows = sqlx::query_as!(
            IncidentRow,
            r#"
            SELECT id, number AS "number!", title, description, severity, state, responsible,
                   subject_kind, subject_dataplane_id, subject_deployment_id, subject_action_id,
                   opened_at, acknowledged_at, resolved_at, resolution, follows
            FROM incidents
            WHERE state = ANY($1)
              AND ($2::timestamptz IS NULL OR (opened_at, id) < ($2::timestamptz, $3::uuid))
            ORDER BY opened_at DESC, id DESC
            LIMIT $4
            "#,
            &states_of(filter),
            after.map(|(at, _)| at),
            after.map(|(_, id)| id),
            (limit + 1) as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list incidents", e))?;

        let next_cursor = if rows.len() > limit {
            rows.truncate(limit);
            rows.last()
                .map(|row| format!("{}|{}", row.opened_at.to_rfc3339(), row.id))
        } else {
            None
        };

        Ok(IncidentPage {
            incidents: hydrate(&mut tx, rows).await?,
            next_cursor,
        })
    }

    async fn append_timeline(&self, entry: &TimelineEntry) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            r#"
            INSERT INTO incident_timeline (
                id, incident_id, at, actor, kind, text, source_author, source_written_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
            entry.id.0,
            entry.incident_id.0,
            entry.at,
            entry.actor.as_ref().map(OperatorSubject::as_str),
            entry.kind.as_str(),
            entry.text,
            entry.source.as_ref().map(|source| source.author.as_str()),
            entry.source.as_ref().map(|source| source.written_at),
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("write a timeline entry", e))?;

        Ok(())
    }

    async fn timeline(&self, incident: IncidentId) -> Result<Vec<TimelineEntry>, CoreError> {
        let mut tx = self.tx.lock().await;

        let rows = sqlx::query_as!(
            TimelineRow,
            r#"
            SELECT id, incident_id, at, actor, kind, text, source_author, source_written_at
            FROM incident_timeline
            WHERE incident_id = $1
            ORDER BY at, id
            "#,
            incident.0,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("read a timeline", e))?;

        rows.into_iter().map(TimelineRow::into_entry).collect()
    }

    async fn with_all_signals_closed(&self, closed: SignalId) -> Result<Vec<Incident>, CoreError> {
        let mut tx = self.tx.lock().await;

        let rows = sqlx::query_as!(
            IncidentRow,
            r#"
            SELECT i.id AS "id!", i.number AS "number!", i.title AS "title!",
                   i.description AS "description?", i.severity AS "severity!",
                   i.state AS "state!", i.responsible AS "responsible?",
                   i.subject_kind AS "subject_kind?",
                   i.subject_dataplane_id AS "subject_dataplane_id?",
                   i.subject_deployment_id AS "subject_deployment_id?",
                   i.subject_action_id AS "subject_action_id?",
                   i.opened_at AS "opened_at!", i.acknowledged_at AS "acknowledged_at?",
                   i.resolved_at AS "resolved_at?", i.resolution AS "resolution?",
                   i.follows AS "follows?"
            FROM incidents i
            JOIN incident_signals attached
              ON attached.incident_id = i.id AND attached.signal_id = $1
            WHERE i.state <> 'resolved'
              AND NOT EXISTS (
                  SELECT 1
                  FROM incident_signals other
                  JOIN signals s ON s.id = other.signal_id
                  WHERE other.incident_id = i.id AND s.closed_at IS NULL
              )
            ORDER BY i.opened_at, i.id
            "#,
            closed.0,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("find incidents whose signals are closed", e))?;

        hydrate(&mut tx, rows).await
    }

    async fn links(&self, incident: IncidentId) -> Result<IncidentLinks, CoreError> {
        let mut tx = self.tx.lock().await;

        let refs = sqlx::query_scalar!(
            r#"
            SELECT refs AS "refs!"
            FROM incident_links
            WHERE incident_id = $1 AND system = 'discord'
            "#,
            incident.0,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("read the links of an incident", e))?;

        let discord = refs
            .map(serde_json::from_value::<DiscordRefs>)
            .transpose()
            .map_err(|e| CoreError::InternalError(format!("discord references: {e}")))?;
        Ok(IncidentLinks { discord })
    }

    async fn set_discord_link(
        &self,
        incident: IncidentId,
        refs: &DiscordRefs,
        at: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let refs = serde_json::to_value(refs)
            .map_err(|e| CoreError::InternalError(format!("discord references: {e}")))?;

        let written = sqlx::query!(
            r#"
            INSERT INTO incident_links (incident_id, system, refs, updated_at)
            SELECT $1::uuid, 'discord', $2::jsonb, $3::timestamptz
            WHERE EXISTS (SELECT 1 FROM incidents WHERE id = $1)
            ON CONFLICT (incident_id, system) DO UPDATE SET
                refs = EXCLUDED.refs,
                updated_at = EXCLUDED.updated_at
            "#,
            incident.0,
            refs,
            at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("link an incident to a chat client", e))?;

        Ok(written.rows_affected() > 0)
    }
}
