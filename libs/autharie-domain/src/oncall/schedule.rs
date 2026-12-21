//! Who is on call, and when.
//!
//! One rotation for the installation. Shift `k` covers
//! `[handover_k, handover_{k+1})`, its primary is `members[k % n]` and its
//! secondary `members[(k + 1) % n]` when there are two members or more.
//! Shifts exist for every integer `k`, before the first handover as well, so
//! no instant is ever without a primary. Overrides and accepted swaps replace
//! the rotation's person for one role during a period.

use std::{fmt, str::FromStr};

use chrono::{
    DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeDelta, TimeZone, Timelike, Utc, Weekday,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    CoreError,
    oncall::{
        actions::{ActionMethod, ActionStyle, OfferedAction},
        links::{ChatUserId, OperatorSubject},
    },
};

pub mod ports;
pub mod service;

pub const MAX_MEMBERS: usize = 20;
pub const MAX_SHIFT_DAYS: u8 = 28;
pub const MAX_WINDOW_WEEKS: i64 = 8;
pub const MAX_OVERRIDE_WEEKS: i64 = 8;
pub const HORIZON_WEEKS: i64 = 52;
pub const MAX_REASON: usize = 200;

pub(crate) fn invalid(reason: impl Into<String>) -> CoreError {
    CoreError::InvalidSchedule {
        reason: reason.into(),
    }
}

pub(crate) fn refused(reason: impl Into<String>) -> CoreError {
    CoreError::ScheduleRefused {
        reason: reason.into(),
    }
}

pub(crate) fn not_found(reason: impl Into<String>) -> CoreError {
    CoreError::ScheduleNotFound {
        reason: reason.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
pub struct OverrideId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
pub struct SwapId(pub Uuid);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Primary,
    Secondary,
}

impl Role {
    pub const ALL: [Self; 2] = [Self::Primary, Self::Secondary];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
        }
    }
}

impl TryFrom<&str> for Role {
    type Error = CoreError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|role| role.as_str() == raw)
            .ok_or_else(|| invalid(format!("'{raw}' is not a role, use primary or secondary")))
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Rotation,
    Override,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShiftDays(u8);

impl ShiftDays {
    pub fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for ShiftDays {
    type Error = CoreError;

    fn try_from(days: u8) -> Result<Self, Self::Error> {
        if days == 0 || days > MAX_SHIFT_DAYS {
            return Err(invalid(format!("a shift lasts 1 to {MAX_SHIFT_DAYS} days")));
        }
        Ok(Self(days))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handover {
    weekday: Weekday,
    time: NaiveTime,
    timezone: Tz,
}

impl Handover {
    pub fn new(weekday: Weekday, time: NaiveTime, timezone: Tz) -> Result<Self, CoreError> {
        if time.second() != 0 || time.nanosecond() != 0 {
            return Err(invalid("a handover time is HH:MM"));
        }
        Ok(Self {
            weekday,
            time,
            timezone,
        })
    }

    pub fn parse(weekday: &str, time: &str, timezone: &str) -> Result<Self, CoreError> {
        let weekday = weekday
            .parse::<Weekday>()
            .map_err(|_| invalid(format!("'{weekday}' is not a weekday")))?;
        let time = NaiveTime::parse_from_str(time, "%H:%M")
            .map_err(|_| invalid("a handover time is HH:MM"))?;
        let timezone = Tz::from_str(timezone)
            .map_err(|_| invalid(format!("'{timezone}' is not a time zone")))?;
        Self::new(weekday, time, timezone)
    }

    pub fn weekday_name(&self) -> &'static str {
        match self.weekday {
            Weekday::Mon => "monday",
            Weekday::Tue => "tuesday",
            Weekday::Wed => "wednesday",
            Weekday::Thu => "thursday",
            Weekday::Fri => "friday",
            Weekday::Sat => "saturday",
            Weekday::Sun => "sunday",
        }
    }

    pub fn weekday_number(&self) -> i16 {
        self.weekday.number_from_monday() as i16
    }

    pub fn time(&self) -> NaiveTime {
        self.time
    }

    pub fn timezone(&self) -> Tz {
        self.timezone
    }

    pub fn from_number(weekday: i16) -> Result<Weekday, CoreError> {
        u8::try_from(weekday - 1)
            .ok()
            .and_then(|days| Weekday::try_from(days).ok())
            .ok_or_else(|| invalid("a weekday is 1 to 7"))
    }

    fn at(&self, date: NaiveDate) -> Result<DateTime<Utc>, CoreError> {
        let local = date.and_time(self.time);
        let zone = &self.timezone;
        zone.from_local_datetime(&local)
            .earliest()
            .or_else(|| {
                zone.from_local_datetime(&(local + Duration::hours(1)))
                    .earliest()
            })
            .map(|at| at.with_timezone(&Utc))
            .ok_or_else(|| invalid(format!("no handover can be placed on {date}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shift {
    pub index: i64,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rotation {
    members: Vec<OperatorSubject>,
    shift_days: ShiftDays,
    handover: Handover,
    starts_on: NaiveDate,
}

impl Rotation {
    pub fn new(
        members: Vec<OperatorSubject>,
        shift_days: ShiftDays,
        handover: Handover,
        starts_on: NaiveDate,
    ) -> Result<Self, CoreError> {
        if members.is_empty() || members.len() > MAX_MEMBERS {
            return Err(invalid(format!(
                "a rotation has 1 to {MAX_MEMBERS} members"
            )));
        }
        for (position, member) in members.iter().enumerate() {
            if members[..position].contains(member) {
                return Err(invalid(format!("{member} appears twice in the rotation")));
            }
        }
        Ok(Self {
            members,
            shift_days,
            handover,
            starts_on,
        })
    }

    pub fn members(&self) -> &[OperatorSubject] {
        &self.members
    }

    pub fn shift_days(&self) -> ShiftDays {
        self.shift_days
    }

    pub fn handover(&self) -> &Handover {
        &self.handover
    }

    pub fn starts_on(&self) -> NaiveDate {
        self.starts_on
    }

    pub fn member_for(&self, role: Role, index: i64) -> Option<&OperatorSubject> {
        let count = self.members.len() as i64;
        let offset = match role {
            Role::Primary => 0,
            Role::Secondary if count >= 2 => 1,
            Role::Secondary => return None,
        };
        self.members
            .get((index + offset).rem_euclid(count) as usize)
    }

    fn first_date(&self) -> NaiveDate {
        let wanted = self.handover.weekday.num_days_from_monday();
        let current = self.starts_on.weekday().num_days_from_monday();
        self.starts_on + Duration::days(i64::from((wanted + 7 - current) % 7))
    }

    fn date_of(&self, index: i64) -> Result<NaiveDate, CoreError> {
        index
            .checked_mul(i64::from(self.shift_days.0))
            .and_then(TimeDelta::try_days)
            .and_then(|offset| self.first_date().checked_add_signed(offset))
            .ok_or_else(|| invalid("that date is out of range"))
    }

    pub fn shift(&self, index: i64) -> Result<Shift, CoreError> {
        let next = index
            .checked_add(1)
            .ok_or_else(|| invalid("that date is out of range"))?;
        Ok(Shift {
            index,
            starts_at: self.handover.at(self.date_of(index)?)?,
            ends_at: self.handover.at(self.date_of(next)?)?,
        })
    }

    pub fn shift_at(&self, at: DateTime<Utc>) -> Result<Shift, CoreError> {
        let local = at.with_timezone(&self.handover.timezone).date_naive();
        let days = (local - self.first_date()).num_days();
        let mut index = days.div_euclid(i64::from(self.shift_days.0));
        let mut shift = self.shift(index)?;
        while shift.starts_at > at {
            index -= 1;
            shift = self.shift(index)?;
        }
        while shift.ends_at <= at {
            index += 1;
            shift = self.shift(index)?;
        }
        Ok(shift)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Override {
    pub id: OverrideId,
    pub role: Role,
    pub subject: OperatorSubject,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub reason: Option<String>,
    pub created_by: OperatorSubject,
}

impl Override {
    pub fn new(
        id: OverrideId,
        role: Role,
        subject: OperatorSubject,
        starts_at: DateTime<Utc>,
        ends_at: DateTime<Utc>,
        reason: Option<&str>,
        created_by: OperatorSubject,
    ) -> Result<Self, CoreError> {
        if ends_at <= starts_at {
            return Err(invalid("an override ends after it starts"));
        }
        if ends_at - starts_at > Duration::weeks(MAX_OVERRIDE_WEEKS) {
            return Err(invalid(format!(
                "an override lasts at most {MAX_OVERRIDE_WEEKS} weeks"
            )));
        }
        let reason = reason.map(str::trim).filter(|text| !text.is_empty());
        if reason.is_some_and(|text| text.chars().count() > MAX_REASON) {
            return Err(invalid(format!(
                "a reason has at most {MAX_REASON} characters"
            )));
        }
        Ok(Self {
            id,
            role,
            subject,
            starts_at,
            ends_at,
            reason: reason.map(str::to_string),
            created_by,
        })
    }

    pub fn covers(&self, at: DateTime<Utc>) -> bool {
        self.starts_at <= at && at < self.ends_at
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.starts_at < other.ends_at && other.starts_at < self.ends_at
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub role: Role,
    pub subject: OperatorSubject,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Current {
    pub primary: OperatorSubject,
    pub secondary: Option<OperatorSubject>,
    pub shift_ends_at: DateTime<Utc>,
}

pub struct Roster<'a> {
    rotation: &'a Rotation,
    overrides: &'a [Override],
}

impl<'a> Roster<'a> {
    pub fn new(rotation: &'a Rotation, overrides: &'a [Override]) -> Self {
        Self {
            rotation,
            overrides,
        }
    }

    pub fn holder(
        &self,
        role: Role,
        at: DateTime<Utc>,
    ) -> Result<Option<(&'a OperatorSubject, Source)>, CoreError> {
        if let Some(found) = self
            .overrides
            .iter()
            .find(|replacement| replacement.role == role && replacement.covers(at))
        {
            return Ok(Some((&found.subject, Source::Override)));
        }
        let shift = self.rotation.shift_at(at)?;
        Ok(self
            .rotation
            .member_for(role, shift.index)
            .map(|subject| (subject, Source::Rotation)))
    }

    pub fn now(&self, at: DateTime<Utc>) -> Result<Current, CoreError> {
        let primary = self
            .holder(Role::Primary, at)?
            .map(|(subject, _)| subject.clone())
            .ok_or_else(|| CoreError::InternalError("a rotation has no primary".to_string()))?;
        let secondary = self
            .holder(Role::Secondary, at)?
            .map(|(subject, _)| subject.clone());
        Ok(Current {
            primary,
            secondary,
            shift_ends_at: self.rotation.shift_at(at)?.ends_at,
        })
    }

    fn breakpoints(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<DateTime<Utc>>, CoreError> {
        let mut points = vec![from, to];
        let mut shift = self.rotation.shift_at(from)?;
        while shift.ends_at < to {
            points.push(shift.ends_at);
            shift = self.rotation.shift(shift.index + 1)?;
        }
        for replacement in self.overrides {
            for point in [replacement.starts_at, replacement.ends_at] {
                if point > from && point < to {
                    points.push(point);
                }
            }
        }
        points.sort_unstable();
        points.dedup();
        Ok(points)
    }

    pub fn segments(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<Segment>, CoreError> {
        let points = self.breakpoints(from, to)?;
        let mut segments: Vec<Segment> = Vec::new();
        for role in Role::ALL {
            let first = segments.len();
            for window in points.windows(2) {
                let Some((subject, source)) = self.holder(role, window[0])? else {
                    continue;
                };
                let extends = segments[first..].last().is_some_and(|last| {
                    last.ends_at == window[0] && &last.subject == subject && last.source == source
                });
                if extends {
                    if let Some(last) = segments.last_mut() {
                        last.ends_at = window[1];
                    }
                } else {
                    segments.push(Segment {
                        role,
                        subject: subject.clone(),
                        starts_at: window[0],
                        ends_at: window[1],
                        source,
                    });
                }
            }
        }
        segments.sort_by_key(|segment| (segment.starts_at, segment.role));
        Ok(segments)
    }

    pub fn ensure_sound(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<(), CoreError> {
        let points = self.breakpoints(from, to)?;
        for at in &points[..points.len() - 1] {
            let primary = self.holder(Role::Primary, *at)?;
            let secondary = self.holder(Role::Secondary, *at)?;
            if let (Some((primary, _)), Some((secondary, _))) = (primary, secondary)
                && primary == secondary
            {
                return Err(refused(format!(
                    "{primary} would be primary and secondary at {at}"
                )));
            }
        }
        Ok(())
    }
}

pub fn check_new_override(
    rotation: &Rotation,
    existing: &[Override],
    new: &Override,
) -> Result<(), CoreError> {
    if existing
        .iter()
        .any(|other| other.role == new.role && other.overlaps(new))
    {
        return Err(refused(format!(
            "another {} override already covers part of that period",
            new.role
        )));
    }
    let mut all = existing.to_vec();
    all.push(new.clone());
    Roster::new(rotation, &all).ensure_sound(new.starts_at, new.ends_at)
}

pub fn check_removal(
    rotation: &Rotation,
    existing: &[Override],
    removed: &Override,
) -> Result<(), CoreError> {
    let remaining: Vec<Override> = existing
        .iter()
        .filter(|other| other.id != removed.id)
        .cloned()
        .collect();
    Roster::new(rotation, &remaining).ensure_sound(removed.starts_at, removed.ends_at)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SwapState {
    Pending,
    Accepted,
    Refused,
    Expired,
}

impl SwapState {
    pub const ALL: [Self; 4] = [Self::Pending, Self::Accepted, Self::Refused, Self::Expired];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Refused => "refused",
            Self::Expired => "expired",
        }
    }
}

impl TryFrom<&str> for SwapState {
    type Error = CoreError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|state| state.as_str() == raw)
            .ok_or_else(|| CoreError::InternalError(format!("unknown swap state '{raw}'")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Swap {
    pub id: SwapId,
    pub role: Role,
    pub shift_starts_at: DateTime<Utc>,
    pub requester: OperatorSubject,
    pub target: OperatorSubject,
    pub state: SwapState,
    pub created_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
}

impl Swap {
    pub fn request(
        id: SwapId,
        role: Role,
        shift_starts_at: DateTime<Utc>,
        requester: OperatorSubject,
        target: OperatorSubject,
        now: DateTime<Utc>,
    ) -> Result<Self, CoreError> {
        if requester == target {
            return Err(invalid("a swap needs another person"));
        }
        Ok(Self {
            id,
            role,
            shift_starts_at,
            requester,
            target,
            state: SwapState::Pending,
            created_at: now,
            decided_at: None,
        })
    }

    pub fn state_at(&self, now: DateTime<Utc>) -> SwapState {
        if self.state == SwapState::Pending && self.shift_starts_at <= now {
            SwapState::Expired
        } else {
            self.state
        }
    }

    fn decide(
        &mut self,
        by: &OperatorSubject,
        outcome: SwapState,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        if by != &self.target {
            return Err(CoreError::PermissionDenied {
                reason: "only the person asked decides a swap".to_string(),
            });
        }
        match self.state_at(now) {
            SwapState::Pending => {}
            SwapState::Expired => return Err(refused("the shift of this swap has started")),
            _ => return Err(refused("this swap is already decided")),
        }
        self.state = outcome;
        self.decided_at = Some(now);
        Ok(())
    }

    pub fn accept(&mut self, by: &OperatorSubject, now: DateTime<Utc>) -> Result<(), CoreError> {
        self.decide(by, SwapState::Accepted, now)
    }

    pub fn refuse(&mut self, by: &OperatorSubject, now: DateTime<Utc>) -> Result<(), CoreError> {
        self.decide(by, SwapState::Refused, now)
    }
}

pub fn check_swap_request(
    roster: &Roster<'_>,
    rotation: &Rotation,
    role: Role,
    shift_starts_at: DateTime<Utc>,
    requester: &OperatorSubject,
    now: DateTime<Utc>,
) -> Result<Shift, CoreError> {
    let shift = rotation.shift_at(shift_starts_at)?;
    if shift.starts_at != shift_starts_at {
        return Err(invalid("shift_starts_at is not the start of a shift"));
    }
    if shift.starts_at <= now {
        return Err(refused("that shift has already started"));
    }
    if shift.starts_at > now + Duration::weeks(HORIZON_WEEKS) {
        return Err(refused(format!(
            "a swap is asked at most {HORIZON_WEEKS} weeks ahead"
        )));
    }
    match roster.holder(role, shift.starts_at)? {
        Some((holder, _)) if holder == requester => Ok(shift),
        _ => Err(refused(format!(
            "{requester} does not hold the {role} role in that shift"
        ))),
    }
}

pub fn swap_override(
    swap: &Swap,
    rotation: &Rotation,
    existing: &[Override],
    id: OverrideId,
) -> Result<Override, CoreError> {
    let shift = rotation.shift_at(swap.shift_starts_at)?;
    let roster = Roster::new(rotation, existing);
    match roster.holder(swap.role, shift.starts_at)? {
        Some((holder, _)) if holder == &swap.requester => {}
        _ => {
            return Err(refused(format!(
                "{} no longer holds the {} role in that shift",
                swap.requester, swap.role
            )));
        }
    }
    let replacement = Override::new(
        id,
        swap.role,
        swap.target.clone(),
        shift.starts_at,
        shift.ends_at,
        Some("Échange de garde"),
        swap.target.clone(),
    )?;
    check_new_override(rotation, existing, &replacement)?;
    Ok(replacement)
}

pub fn swap_actions(id: SwapId, state: SwapState) -> Result<Vec<OfferedAction>, CoreError> {
    if state != SwapState::Pending {
        return Ok(Vec::new());
    }
    let base = format!("/platform/oncall/swaps/{}", id.0);
    Ok(vec![
        OfferedAction::new(
            "oncall.swap_accept",
            "Accepter",
            ActionStyle::Success,
            ActionMethod::Post,
            format!("{base}/accept"),
        )?,
        OfferedAction::new(
            "oncall.swap_refuse",
            "Refuser",
            ActionStyle::Danger,
            ActionMethod::Post,
            format!("{base}/refuse"),
        )?,
    ])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonRef {
    Subject(OperatorSubject),
    Discord(ChatUserId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OncallPerson {
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discord_user_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OnCallNow {
    pub primary: OncallPerson,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<OncallPerson>,
    pub shift_ends_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SegmentView {
    pub role: Role,
    pub person: OncallPerson,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ScheduleView {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub segments: Vec<SegmentView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HandoverView {
    pub weekday: String,
    pub time: String,
    pub timezone: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RotationView {
    pub members: Vec<OncallPerson>,
    pub shift_days: u8,
    pub handover: HandoverView,
    pub starts_on: NaiveDate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OverrideView {
    pub id: OverrideId,
    pub role: Role,
    pub person: OncallPerson,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub created_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SwapView {
    pub id: SwapId,
    pub role: Role,
    pub shift_starts_at: DateTime<Utc>,
    pub shift_ends_at: DateTime<Utc>,
    pub requester: OncallPerson,
    pub target: OncallPerson,
    pub state: SwapState,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided_at: Option<DateTime<Utc>>,
    pub actions: Vec<OfferedAction>,
}

#[cfg(test)]
mod tests;
