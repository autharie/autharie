use std::future::Future;

use chrono::{DateTime, Utc};

use crate::{
    CoreError,
    oncall::links::{ChatUserId, OperatorSubject},
};

use super::{Override, OverrideId, Rotation, Swap, SwapId};

pub trait ScheduleRepository: Send + Sync {
    fn rotation(&self) -> impl Future<Output = Result<Option<Rotation>, CoreError>> + Send;

    /// Locks the rotation row for the rest of the transaction, so two writers
    /// of the schedule never check against the same picture.
    fn rotation_for_update(
        &self,
    ) -> impl Future<Output = Result<Option<Rotation>, CoreError>> + Send;

    fn save_rotation(
        &self,
        rotation: &Rotation,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Overrides whose period meets `[from, to)`.
    fn overrides_overlapping(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> impl Future<Output = Result<Vec<Override>, CoreError>> + Send;

    fn find_override(
        &self,
        id: OverrideId,
    ) -> impl Future<Output = Result<Option<Override>, CoreError>> + Send;

    fn insert_override(
        &self,
        replacement: &Override,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn delete_override(
        &self,
        id: OverrideId,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn insert_swap(&self, swap: &Swap) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn find_swap_for_update(
        &self,
        id: SwapId,
    ) -> impl Future<Output = Result<Option<Swap>, CoreError>> + Send;

    fn save_swap(&self, swap: &Swap) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn discord_ids(
        &self,
        subjects: &[&OperatorSubject],
    ) -> impl Future<Output = Result<Vec<(OperatorSubject, ChatUserId)>, CoreError>> + Send;

    fn subject_of_discord(
        &self,
        chat_user: &ChatUserId,
    ) -> impl Future<Output = Result<Option<OperatorSubject>, CoreError>> + Send;
}
