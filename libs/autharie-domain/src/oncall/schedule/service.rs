use std::collections::HashMap;
use std::str::FromStr;

use autharie_auth::Identity;
use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use crate::{
    CoreError,
    audit::{
        AuditChange,
        fleet::{
            FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
            ports::FleetAuditRepository, service::fleet_actor,
        },
    },
    generate_uuid_v7,
    oncall::{
        events::OncallEventKind,
        feed::{OncallEventRepository, require_feed_reader},
        links::OperatorSubject,
    },
    platform::{PlatformRight, ports::PlatformPolicy},
};

use super::{
    HORIZON_WEEKS, HandoverView, MAX_OVERRIDE_WEEKS, MAX_WINDOW_WEEKS, OnCallNow, OncallPerson,
    Override, OverrideId, OverrideView, PersonRef, Role, Roster, Rotation, RotationView,
    ScheduleView, SegmentView, Swap, SwapId, SwapView, check_new_override, check_removal,
    check_swap_request, invalid, not_found, ports::ScheduleRepository, refused, swap_actions,
    swap_override,
};

fn no_rotation() -> CoreError {
    not_found("no rotation")
}

fn actor_of(identity: &Identity) -> Result<OperatorSubject, CoreError> {
    OperatorSubject::from_str(identity.id()).map_err(|_| CoreError::PermissionDenied {
        reason: "only an operator can change the on-call schedule".to_string(),
    })
}

fn change(
    before: serde_json::Value,
    after: serde_json::Value,
) -> Result<Option<AuditChange>, CoreError> {
    AuditChange::new(before, after).map(Some)
}

fn json_of<T: serde::Serialize>(value: &T) -> Result<serde_json::Value, CoreError> {
    serde_json::to_value(value)
        .map_err(|e| CoreError::InternalError(format!("on-call payload: {e}")))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideRequest {
    pub role: Role,
    pub person: PersonRef,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub reason: Option<String>,
}

struct Directory(HashMap<String, String>);

impl Directory {
    fn person(&self, subject: &OperatorSubject) -> OncallPerson {
        OncallPerson {
            subject: subject.as_str().to_string(),
            discord_user_id: self.0.get(subject.as_str()).cloned(),
        }
    }
}

pub struct ScheduleServiceImpl<S, E, A, P>
where
    S: ScheduleRepository,
    E: OncallEventRepository,
    A: FleetAuditRepository,
    P: PlatformPolicy,
{
    schedule: S,
    events: E,
    audit: A,
    policy: P,
}

impl<S, E, A, P> ScheduleServiceImpl<S, E, A, P>
where
    S: ScheduleRepository,
    E: OncallEventRepository,
    A: FleetAuditRepository,
    P: PlatformPolicy,
{
    pub fn new(schedule: S, events: E, audit: A, policy: P) -> Self {
        Self {
            schedule,
            events,
            audit,
            policy,
        }
    }

    async fn writer(&self, identity: &Identity) -> Result<OperatorSubject, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;
        actor_of(identity)
    }

    async fn locked_rotation(&self) -> Result<Rotation, CoreError> {
        self.schedule
            .rotation_for_update()
            .await?
            .ok_or_else(no_rotation)
    }

    async fn directory(&self, subjects: Vec<&OperatorSubject>) -> Result<Directory, CoreError> {
        let mut subjects = subjects;
        subjects.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        subjects.dedup();
        let found = self.schedule.discord_ids(&subjects).await?;
        Ok(Directory(
            found
                .into_iter()
                .map(|(subject, chat_user)| (subject.as_str().to_string(), chat_user.to_string()))
                .collect(),
        ))
    }

    async fn resolve(&self, person: PersonRef) -> Result<OperatorSubject, CoreError> {
        match person {
            PersonRef::Subject(subject) => Ok(subject),
            PersonRef::Discord(chat_user) => self
                .schedule
                .subject_of_discord(&chat_user)
                .await?
                .ok_or_else(|| {
                    not_found("no operator is linked to this Discord account, link it first")
                }),
        }
    }

    async fn rotation_view(&self, rotation: &Rotation) -> Result<RotationView, CoreError> {
        let directory = self.directory(rotation.members().iter().collect()).await?;
        let handover = rotation.handover();
        Ok(RotationView {
            members: rotation
                .members()
                .iter()
                .map(|member| directory.person(member))
                .collect(),
            shift_days: rotation.shift_days().get(),
            handover: HandoverView {
                weekday: handover.weekday_name().to_string(),
                time: handover.time().format("%H:%M").to_string(),
                timezone: handover.timezone().name().to_string(),
            },
            starts_on: rotation.starts_on(),
        })
    }

    async fn override_view(&self, replacement: &Override) -> Result<OverrideView, CoreError> {
        let directory = self.directory(vec![&replacement.subject]).await?;
        Ok(OverrideView {
            id: replacement.id,
            role: replacement.role,
            person: directory.person(&replacement.subject),
            starts_at: replacement.starts_at,
            ends_at: replacement.ends_at,
            reason: replacement.reason.clone(),
            created_by: replacement.created_by.as_str().to_string(),
        })
    }

    async fn swap_view(
        &self,
        rotation: &Rotation,
        swap: &Swap,
        now: DateTime<Utc>,
    ) -> Result<SwapView, CoreError> {
        let directory = self.directory(vec![&swap.requester, &swap.target]).await?;
        let state = swap.state_at(now);
        Ok(SwapView {
            id: swap.id,
            role: swap.role,
            shift_starts_at: swap.shift_starts_at,
            shift_ends_at: rotation.shift_at(swap.shift_starts_at)?.ends_at,
            requester: directory.person(&swap.requester),
            target: directory.person(&swap.target),
            state,
            created_at: swap.created_at,
            decided_at: swap.decided_at,
            actions: swap_actions(swap.id, state)?,
        })
    }

    async fn record(
        &self,
        identity: &Identity,
        action: FleetAuditAction,
        target: FleetTarget,
        change: Option<AuditChange>,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.audit
            .append(FleetAuditEntry::record(
                FleetAuditEntryId(generate_uuid_v7()),
                fleet_actor(identity),
                action,
                target,
                change,
                at,
            ))
            .await
    }

    pub async fn now(&self, identity: Identity, at: DateTime<Utc>) -> Result<OnCallNow, CoreError> {
        require_feed_reader(&self.policy, identity).await?;
        let rotation = self.schedule.rotation().await?.ok_or_else(no_rotation)?;
        let overrides = self
            .schedule
            .overrides_overlapping(at, at + Duration::seconds(1))
            .await?;
        let current = Roster::new(&rotation, &overrides).now(at)?;

        let mut subjects = vec![&current.primary];
        subjects.extend(current.secondary.as_ref());
        let directory = self.directory(subjects).await?;
        Ok(OnCallNow {
            primary: directory.person(&current.primary),
            secondary: current.secondary.as_ref().map(|s| directory.person(s)),
            shift_ends_at: current.shift_ends_at,
        })
    }

    pub async fn schedule(
        &self,
        identity: Identity,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<ScheduleView, CoreError> {
        require_feed_reader(&self.policy, identity).await?;
        if to <= from {
            return Err(invalid("to must be after from"));
        }
        if to - from > Duration::weeks(MAX_WINDOW_WEEKS) {
            return Err(invalid(format!(
                "a schedule covers at most {MAX_WINDOW_WEEKS} weeks"
            )));
        }
        let rotation = self.schedule.rotation().await?.ok_or_else(no_rotation)?;
        let overrides = self.schedule.overrides_overlapping(from, to).await?;
        let segments = Roster::new(&rotation, &overrides).segments(from, to)?;

        let directory = self
            .directory(segments.iter().map(|s| &s.subject).collect())
            .await?;
        Ok(ScheduleView {
            from,
            to,
            segments: segments
                .iter()
                .map(|segment| SegmentView {
                    role: segment.role,
                    person: directory.person(&segment.subject),
                    starts_at: segment.starts_at,
                    ends_at: segment.ends_at,
                    source: segment.source,
                })
                .collect(),
        })
    }

    pub async fn rotation(&self, identity: Identity) -> Result<RotationView, CoreError> {
        require_feed_reader(&self.policy, identity).await?;
        let rotation = self.schedule.rotation().await?.ok_or_else(no_rotation)?;
        self.rotation_view(&rotation).await
    }

    pub async fn save_rotation(
        &self,
        identity: Identity,
        rotation: Rotation,
        now: DateTime<Utc>,
    ) -> Result<RotationView, CoreError> {
        self.writer(&identity).await?;
        let before = match self.schedule.rotation_for_update().await? {
            Some(previous) => json_of(&self.rotation_view(&previous).await?)?,
            None => json!({ "rotation": null }),
        };

        let reach = now + Duration::weeks(HORIZON_WEEKS + MAX_OVERRIDE_WEEKS);
        let overrides = self.schedule.overrides_overlapping(now, reach).await?;
        if let Some(until) = overrides.iter().map(|o| o.ends_at).max()
            && until > now
        {
            Roster::new(&rotation, &overrides).ensure_sound(now, until)?;
        }

        self.schedule.save_rotation(&rotation, now).await?;
        let view = self.rotation_view(&rotation).await?;
        self.record(
            &identity,
            FleetAuditAction::OncallRotationSaved,
            FleetTarget::OncallRotation,
            change(before, json_of(&view)?)?,
            now,
        )
        .await?;
        Ok(view)
    }

    pub async fn create_override(
        &self,
        identity: Identity,
        request: OverrideRequest,
        now: DateTime<Utc>,
    ) -> Result<OverrideView, CoreError> {
        let actor = self.writer(&identity).await?;
        let subject = self.resolve(request.person).await?;
        let replacement = Override::new(
            OverrideId(generate_uuid_v7()),
            request.role,
            subject,
            request.starts_at,
            request.ends_at,
            request.reason.as_deref(),
            actor,
        )?;
        if replacement.ends_at <= now {
            return Err(refused("that period is already over"));
        }
        if replacement.starts_at > now + Duration::weeks(HORIZON_WEEKS) {
            return Err(refused(format!(
                "an override starts at most {HORIZON_WEEKS} weeks ahead"
            )));
        }

        let rotation = self.locked_rotation().await?;
        let existing = self
            .schedule
            .overrides_overlapping(replacement.starts_at, replacement.ends_at)
            .await?;
        check_new_override(&rotation, &existing, &replacement)?;

        self.schedule.insert_override(&replacement, now).await?;
        let view = self.override_view(&replacement).await?;
        self.record(
            &identity,
            FleetAuditAction::OncallOverrideCreated,
            FleetTarget::OncallOverride { id: replacement.id },
            change(json!({ "override": null }), json!({ "override": view }))?,
            now,
        )
        .await?;
        Ok(view)
    }

    pub async fn delete_override(
        &self,
        identity: Identity,
        id: OverrideId,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.writer(&identity).await?;
        let rotation = self.locked_rotation().await?;
        let removed = self
            .schedule
            .find_override(id)
            .await?
            .ok_or_else(|| not_found("no such override"))?;
        let existing = self
            .schedule
            .overrides_overlapping(removed.starts_at, removed.ends_at)
            .await?;
        check_removal(&rotation, &existing, &removed)?;

        let view = self.override_view(&removed).await?;
        self.schedule.delete_override(id).await?;
        self.record(
            &identity,
            FleetAuditAction::OncallOverrideDeleted,
            FleetTarget::OncallOverride { id },
            change(json!({ "override": view }), json!({ "override": null }))?,
            now,
        )
        .await
    }

    pub async fn request_swap(
        &self,
        identity: Identity,
        role: Role,
        shift_starts_at: DateTime<Utc>,
        target: PersonRef,
        now: DateTime<Utc>,
    ) -> Result<SwapView, CoreError> {
        let requester = self.writer(&identity).await?;
        let target = self.resolve(target).await?;
        let rotation = self.locked_rotation().await?;
        let reach = shift_starts_at + Duration::seconds(1);
        let overrides = self
            .schedule
            .overrides_overlapping(shift_starts_at, reach)
            .await?;
        check_swap_request(
            &Roster::new(&rotation, &overrides),
            &rotation,
            role,
            shift_starts_at,
            &requester,
            now,
        )?;

        let swap = Swap::request(
            SwapId(generate_uuid_v7()),
            role,
            shift_starts_at,
            requester,
            target,
            now,
        )?;
        self.schedule.insert_swap(&swap).await?;

        let view = self.swap_view(&rotation, &swap, now).await?;
        self.events
            .append(
                OncallEventKind::OncallSwapRequested,
                json!({ "swap": view }),
                now,
            )
            .await?;
        Ok(view)
    }

    async fn locked_swap(&self, id: SwapId) -> Result<Swap, CoreError> {
        self.schedule
            .find_swap_for_update(id)
            .await?
            .ok_or_else(|| not_found("no such swap"))
    }

    pub async fn accept_swap(
        &self,
        identity: Identity,
        id: SwapId,
        now: DateTime<Utc>,
    ) -> Result<SwapView, CoreError> {
        let actor = self.writer(&identity).await?;
        let rotation = self.locked_rotation().await?;
        let mut swap = self.locked_swap(id).await?;
        swap.accept(&actor, now)?;

        let shift = rotation.shift_at(swap.shift_starts_at)?;
        let existing = self
            .schedule
            .overrides_overlapping(shift.starts_at, shift.ends_at)
            .await?;
        let replacement =
            swap_override(&swap, &rotation, &existing, OverrideId(generate_uuid_v7()))?;

        self.schedule.insert_override(&replacement, now).await?;
        self.schedule.save_swap(&swap).await?;
        self.record(
            &identity,
            FleetAuditAction::OncallSwapAccepted,
            FleetTarget::OncallSwap { id },
            change(
                json!({ "state": "pending" }),
                json!({ "state": "accepted", "override_id": replacement.id.0 }),
            )?,
            now,
        )
        .await?;
        self.swap_view(&rotation, &swap, now).await
    }

    pub async fn refuse_swap(
        &self,
        identity: Identity,
        id: SwapId,
        now: DateTime<Utc>,
    ) -> Result<SwapView, CoreError> {
        let actor = self.writer(&identity).await?;
        let rotation = self.locked_rotation().await?;
        let mut swap = self.locked_swap(id).await?;
        swap.refuse(&actor, now)?;
        self.schedule.save_swap(&swap).await?;
        self.swap_view(&rotation, &swap, now).await
    }
}

#[cfg(test)]
mod tests;
