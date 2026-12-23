use std::time::Duration;

use autharie_domain::{
    CoreError,
    dataplane::{
        entities::DataPlane,
        provisioner::ProvisionTarget,
        shape::ClusterShape,
        value_objects::{Capacity, ClaimRenewal, DataPlaneId, DeploymentResources},
    },
};

#[derive(Debug, Clone)]
pub struct ClaimedCluster {
    pub data_plane: DataPlane,
    pub target: ProvisionTarget,
    pub resources: DeploymentResources,
}

/// The end of a claimed work is recorded only by the worker that holds the
/// claim: `complete`, `fail` and their reshape counterparts answer false once
/// another worker has claimed the plane.
pub trait ClusterQueue: Send + Sync {
    fn claim(
        &self,
        lease: Duration,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<ClaimedCluster>, CoreError>> + Send;

    /// Extends a provisioning claim this worker still holds by `lease` from
    /// now.
    fn renew_claim(
        &self,
        id: &DataPlaneId,
        lease: Duration,
    ) -> impl Future<Output = Result<ClaimRenewal, CoreError>> + Send;

    fn complete(
        &self,
        data_plane: &DataPlane,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn fail(
        &self,
        id: &DataPlaneId,
        reason: &str,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn fail_silent(
        &self,
        silent_for: Duration,
    ) -> impl Future<Output = Result<Vec<DataPlaneId>, CoreError>> + Send;

    /// The planes to tear down, the ones never attempted first, then the least
    /// recently attempted. A plane attempted less than `retry_after` ago is left
    /// out, so the ones that keep failing do not hold the others back.
    fn teardown_candidates(
        &self,
        retry_after: Duration,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<DataPlane>, CoreError>> + Send;

    fn begin_teardown(
        &self,
        id: &DataPlaneId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn disable(&self, id: &DataPlaneId) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn awaiting_deletion(
        &self,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<DataPlaneId>, CoreError>> + Send;

    fn confirm_deleted(
        &self,
        id: &DataPlaneId,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn removable(
        &self,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<DataPlaneId>, CoreError>> + Send;

    fn remove_released(
        &self,
        id: &DataPlaneId,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn claim_reshapes(
        &self,
        lease: Duration,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<DataPlane>, CoreError>> + Send;

    /// Extends a reshape claim this worker still holds by `lease` from now.
    fn renew_reshape_claim(
        &self,
        id: &DataPlaneId,
        lease: Duration,
    ) -> impl Future<Output = Result<ClaimRenewal, CoreError>> + Send;

    fn complete_reshape(
        &self,
        id: &DataPlaneId,
        shape: &ClusterShape,
        capacity: &Capacity,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    /// Keeps the pending shape, says why it is not applied yet, and lets it be
    /// claimed again after `retry_after`.
    fn defer_reshape(
        &self,
        id: &DataPlaneId,
        reason: &str,
        retry_after: Duration,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn fail_reshape(
        &self,
        id: &DataPlaneId,
        reason: &str,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}
