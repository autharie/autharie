use std::str::FromStr;

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    oncall::{
        links::{ChatUserId, OperatorSubject},
        schedule::{
            Handover, Override, OverrideId, Role, Rotation, ShiftDays, Swap, SwapId, SwapState,
            ports::ScheduleRepository,
        },
    },
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

fn failed(what: &str, e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to {what}: {e}"),
    }
}

fn corrupt(what: &str) -> CoreError {
    CoreError::InternalError(format!("on-call schedule row is inconsistent: {what}"))
}

fn subject(raw: &str) -> Result<OperatorSubject, CoreError> {
    OperatorSubject::try_from(raw).map_err(|_| corrupt("subject"))
}

struct RotationRow {
    members: Vec<String>,
    shift_days: i16,
    handover_weekday: i16,
    handover_time: NaiveTime,
    handover_zone: String,
    starts_on: NaiveDate,
}

impl RotationRow {
    fn into_rotation(self) -> Result<Rotation, CoreError> {
        let members = self
            .members
            .iter()
            .map(|raw| subject(raw))
            .collect::<Result<Vec<_>, _>>()?;
        let shift_days = u8::try_from(self.shift_days)
            .map_err(|_| corrupt("shift_days"))
            .and_then(ShiftDays::try_from)?;
        let zone = Tz::from_str(&self.handover_zone).map_err(|_| corrupt("handover_zone"))?;
        let handover = Handover::new(
            Handover::from_number(self.handover_weekday)?,
            self.handover_time,
            zone,
        )?;
        Rotation::new(members, shift_days, handover, self.starts_on)
    }
}

struct OverrideRow {
    id: Uuid,
    role: String,
    subject: String,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    reason: Option<String>,
    created_by: String,
}

impl OverrideRow {
    fn into_override(self) -> Result<Override, CoreError> {
        Override::new(
            OverrideId(self.id),
            Role::try_from(self.role.as_str())?,
            subject(&self.subject)?,
            self.starts_at,
            self.ends_at,
            self.reason.as_deref(),
            subject(&self.created_by)?,
        )
    }
}

struct SwapRow {
    id: Uuid,
    role: String,
    shift_starts_at: DateTime<Utc>,
    requester: String,
    target: String,
    state: String,
    created_at: DateTime<Utc>,
    decided_at: Option<DateTime<Utc>>,
}

impl SwapRow {
    fn into_swap(self) -> Result<Swap, CoreError> {
        Ok(Swap {
            id: SwapId(self.id),
            role: Role::try_from(self.role.as_str())?,
            shift_starts_at: self.shift_starts_at,
            requester: subject(&self.requester)?,
            target: subject(&self.target)?,
            state: SwapState::try_from(self.state.as_str())?,
            created_at: self.created_at,
            decided_at: self.decided_at,
        })
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = OncallSchedule, backend = Postgres)]
pub struct PostgresOncallScheduleRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresOncallScheduleRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl ScheduleRepository for PostgresOncallScheduleRepository<'_> {
    async fn rotation(&self) -> Result<Option<Rotation>, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_as!(
            RotationRow,
            r#"
            SELECT members, shift_days, handover_weekday, handover_time, handover_zone, starts_on
            FROM oncall_rotation
            "#
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("read the rotation", e))?
        .map(RotationRow::into_rotation)
        .transpose()
    }

    async fn rotation_for_update(&self) -> Result<Option<Rotation>, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_as!(
            RotationRow,
            r#"
            SELECT members, shift_days, handover_weekday, handover_time, handover_zone, starts_on
            FROM oncall_rotation
            FOR UPDATE
            "#
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("lock the rotation", e))?
        .map(RotationRow::into_rotation)
        .transpose()
    }

    async fn save_rotation(&self, rotation: &Rotation, at: DateTime<Utc>) -> Result<(), CoreError> {
        let members: Vec<String> = rotation
            .members()
            .iter()
            .map(|member| member.as_str().to_string())
            .collect();
        let handover = rotation.handover();
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO oncall_rotation (
                id, members, shift_days, handover_weekday, handover_time, handover_zone,
                starts_on, updated_at
            )
            VALUES (TRUE, $1, $2, $3, $4, $5, $6, $7)
            ON CONFLICT (id) DO UPDATE SET
                members = EXCLUDED.members,
                shift_days = EXCLUDED.shift_days,
                handover_weekday = EXCLUDED.handover_weekday,
                handover_time = EXCLUDED.handover_time,
                handover_zone = EXCLUDED.handover_zone,
                starts_on = EXCLUDED.starts_on,
                updated_at = EXCLUDED.updated_at
            "#,
            &members,
            i16::from(rotation.shift_days().get()),
            handover.weekday_number(),
            handover.time(),
            handover.timezone().name(),
            rotation.starts_on(),
            at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("save the rotation", e))?;
        Ok(())
    }

    async fn overrides_overlapping(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<Override>, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_as!(
            OverrideRow,
            r#"
            SELECT id, role, subject, starts_at, ends_at, reason, created_by
            FROM oncall_overrides
            WHERE starts_at < $2 AND ends_at > $1
            ORDER BY starts_at, id
            "#,
            from,
            to,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list overrides", e))?
        .into_iter()
        .map(OverrideRow::into_override)
        .collect()
    }

    async fn find_override(&self, id: OverrideId) -> Result<Option<Override>, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_as!(
            OverrideRow,
            r#"
            SELECT id, role, subject, starts_at, ends_at, reason, created_by
            FROM oncall_overrides
            WHERE id = $1
            "#,
            id.0,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("read an override", e))?
        .map(OverrideRow::into_override)
        .transpose()
    }

    async fn insert_override(
        &self,
        replacement: &Override,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO oncall_overrides (
                id, role, subject, starts_at, ends_at, reason, created_by, created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
            replacement.id.0,
            replacement.role.as_str(),
            replacement.subject.as_str(),
            replacement.starts_at,
            replacement.ends_at,
            replacement.reason.as_deref(),
            replacement.created_by.as_str(),
            at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("store an override", e))?;
        Ok(())
    }

    async fn delete_override(&self, id: OverrideId) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let result = sqlx::query!("DELETE FROM oncall_overrides WHERE id = $1", id.0)
            .execute(&mut ***tx)
            .await
            .map_err(|e| failed("delete an override", e))?;
        Ok(result.rows_affected() > 0)
    }

    async fn insert_swap(&self, swap: &Swap) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO oncall_swaps (
                id, role, shift_starts_at, requester, target, state, created_at, decided_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
            swap.id.0,
            swap.role.as_str(),
            swap.shift_starts_at,
            swap.requester.as_str(),
            swap.target.as_str(),
            swap.state.as_str(),
            swap.created_at,
            swap.decided_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("store a swap", e))?;
        Ok(())
    }

    async fn find_swap_for_update(&self, id: SwapId) -> Result<Option<Swap>, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_as!(
            SwapRow,
            r#"
            SELECT id, role, shift_starts_at, requester, target, state, created_at, decided_at
            FROM oncall_swaps
            WHERE id = $1
            FOR UPDATE
            "#,
            id.0,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("read a swap", e))?
        .map(SwapRow::into_swap)
        .transpose()
    }

    async fn save_swap(&self, swap: &Swap) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            "UPDATE oncall_swaps SET state = $2, decided_at = $3 WHERE id = $1",
            swap.id.0,
            swap.state.as_str(),
            swap.decided_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("update a swap", e))?;
        Ok(())
    }

    async fn discord_ids(
        &self,
        subjects: &[&OperatorSubject],
    ) -> Result<Vec<(OperatorSubject, ChatUserId)>, CoreError> {
        let names: Vec<String> = subjects
            .iter()
            .map(|subject| subject.as_str().to_string())
            .collect();
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            SELECT subject, chat_user_id
            FROM oncall_chat_links
            WHERE system = 'discord' AND subject = ANY($1)
            "#,
            &names,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("read chat links", e))?
        .into_iter()
        .map(|row| {
            Ok((
                subject(&row.subject)?,
                ChatUserId::try_from(row.chat_user_id.as_str())?,
            ))
        })
        .collect()
    }

    async fn subject_of_discord(
        &self,
        chat_user: &ChatUserId,
    ) -> Result<Option<OperatorSubject>, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_scalar!(
            "SELECT subject FROM oncall_chat_links WHERE system = 'discord' AND chat_user_id = $1",
            chat_user.as_str(),
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("resolve a chat user", e))?
        .map(|raw| subject(&raw))
        .transpose()
    }
}
