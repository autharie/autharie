use std::{pin::pin, time::Duration};

use autharie_domain::{
    CoreError,
    dataplane::{
        credential::CredentialError,
        entities::DataPlane,
        ports::HeraldIdentityProvisioner,
        provisioner::{ClusterProvisioner, ProvisionError, ProvisionRequest},
        value_objects::{ClaimRenewal, DataPlaneId, DataPlaneStatus},
    },
};
use futures::future::{Either, join_all, select};
use tokio::time::{Instant, sleep_until, timeout_at};
use tracing::{error, info, warn};

use super::ports::{ClaimedCluster, ClusterQueue};

const GENERIC_FAILURE: &str = "the cluster could not be created because of an internal error";
const GENERIC_RESHAPE_FAILURE: &str =
    "the cluster could not be reshaped because of an internal error";

/// Each attempt may wait for the cluster as long as the provider's own timeout,
/// and the builds wait behind it.
const RESHAPE_RETRY_AFTER: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerSettings {
    /// How long a claim lasts without renewal. The worker renews it every
    /// third of it while it builds or reshapes the cluster, so a worker that
    /// stops holds nothing after one lease.
    pub claim_lease: Duration,
    pub batch: u32,
    pub heartbeat_deadline: Duration,
    /// How long a plane waits before its teardown is attempted again.
    pub teardown_retry_after: Duration,
}

impl Default for WorkerSettings {
    fn default() -> Self {
        Self {
            claim_lease: Duration::from_secs(3 * 60),
            batch: 4,
            heartbeat_deadline: Duration::from_secs(30 * 60),
            teardown_retry_after: Duration::from_secs(5 * 60),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProvisionReport {
    pub provisioned: u32,
    pub failed: u32,
    pub deferred: u32,
    pub silent: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TeardownReport {
    pub released: u32,
    pub retrying: u32,
    pub confirmed: u32,
    pub removed: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReshapeReport {
    pub reshaped: u32,
    pub failed: u32,
    pub deferred: u32,
}

enum ClaimEnd {
    Released,
    Lost,
}

#[derive(Clone, Copy)]
enum Claim {
    Build,
    Reshape,
}

enum Outcome {
    Provisioned,
    Failed,
    Deferred,
}

pub struct ClusterWorker<Q, P, I> {
    queue: Q,
    provisioner: P,
    identities: I,
    settings: WorkerSettings,
}

impl<Q, P, I> ClusterWorker<Q, P, I>
where
    Q: ClusterQueue,
    P: ClusterProvisioner,
    I: HeraldIdentityProvisioner,
{
    pub fn new(queue: Q, provisioner: P, identities: I, settings: WorkerSettings) -> Self {
        Self {
            queue,
            provisioner,
            identities,
            settings,
        }
    }

    pub async fn provision_pending(&self) -> Result<ProvisionReport, CoreError> {
        let mut report = ProvisionReport::default();
        match self
            .queue
            .fail_silent(self.settings.heartbeat_deadline)
            .await
        {
            Ok(silent) => {
                for id in &silent {
                    error!(
                        data_plane_id = %id,
                        "the cluster was built but its Herald never called in, the plane is failed and its cluster released"
                    );
                }
                report.silent = silent.len() as u32;
            }
            Err(error) => {
                error!(%error, "failing the clusters whose Herald never called in did not run, it is retried on the next pass");
            }
        }

        let claimed_at = Instant::now();
        let claimed = self
            .queue
            .claim(self.settings.claim_lease, self.settings.batch)
            .await?;

        let outcomes = join_all(claimed.into_iter().map(|cluster| {
            let id = cluster.data_plane.id;
            self.holding(id, Claim::Build, claimed_at, self.provision_one(cluster))
        }))
        .await;

        for outcome in outcomes {
            match outcome {
                Outcome::Provisioned => report.provisioned += 1,
                Outcome::Failed => report.failed += 1,
                Outcome::Deferred => report.deferred += 1,
            }
        }
        Ok(report)
    }

    pub async fn teardown_released(&self) -> Result<TeardownReport, CoreError> {
        let mut report = TeardownReport::default();
        for id in self.queue.awaiting_deletion(self.settings.batch).await? {
            self.confirm_deletion(&id, &mut report).await;
        }

        let candidates = self
            .queue
            .teardown_candidates(self.settings.teardown_retry_after, self.settings.batch)
            .await?;
        for data_plane in candidates {
            match self.tear_down(&data_plane).await {
                Ok(()) => {
                    report.released += 1;
                    self.confirm_deletion(&data_plane.id, &mut report).await;
                }
                Err(error) => {
                    error!(
                        data_plane_id = %data_plane.id,
                        %error,
                        "tearing a cluster down failed, it is retried later"
                    );
                    report.retrying += 1;
                }
            }
        }

        self.remove_released(&mut report).await;
        Ok(report)
    }

    async fn remove_released(&self, report: &mut TeardownReport) {
        let removable = match self.queue.removable(self.settings.batch).await {
            Ok(removable) => removable,
            Err(error) => {
                error!(%error, "listing the released clusters to remove failed, it is retried on the next pass");
                report.retrying += 1;
                return;
            }
        };
        for id in removable {
            match self.queue.remove_released(&id).await {
                Ok(true) => {
                    info!(data_plane_id = %id, "data plane of a deleted deployment removed");
                    report.removed += 1;
                }
                Ok(false) => {}
                Err(error) => {
                    error!(
                        data_plane_id = %id,
                        %error,
                        "removing the data plane of a deleted deployment failed, it is retried on the next pass"
                    );
                    report.retrying += 1;
                }
            }
        }
    }

    pub async fn reshape_pending(&self) -> Result<ReshapeReport, CoreError> {
        let claimed_at = Instant::now();
        let claimed = self
            .queue
            .claim_reshapes(self.settings.claim_lease, self.settings.batch)
            .await?;

        let outcomes = join_all(claimed.into_iter().map(|data_plane| {
            let id = data_plane.id;
            self.holding(id, Claim::Reshape, claimed_at, self.reshape_one(data_plane))
        }))
        .await;

        let mut report = ReshapeReport::default();
        for outcome in outcomes {
            match outcome {
                Outcome::Provisioned => report.reshaped += 1,
                Outcome::Failed => report.failed += 1,
                Outcome::Deferred => report.deferred += 1,
            }
        }
        Ok(report)
    }

    /// Runs `work` while the claim made at `claimed_at` is renewed.
    ///
    /// The work is dropped where it stands once the claim is lost: the worker
    /// that takes the plane over starts by releasing what it finds, and two of
    /// them must not work on one cluster. A claim that could not be renewed for
    /// a whole lease counts as lost, since another worker may take it from then
    /// on.
    async fn holding(
        &self,
        id: DataPlaneId,
        claim: Claim,
        claimed_at: Instant,
        work: impl Future<Output = Outcome>,
    ) -> Outcome {
        match select(pin!(work), pin!(self.keep_claim(id, claim, claimed_at))).await {
            Either::Left((done, _)) => done,
            Either::Right((ClaimEnd::Released, work)) => {
                warn!(data_plane_id = %id, "the claim ended while the cluster work runs, it is no longer renewed");
                work.await
            }
            Either::Right((ClaimEnd::Lost, _)) => {
                error!(data_plane_id = %id, "the claim was lost while the cluster work ran, the work is stopped");
                Outcome::Deferred
            }
        }
    }

    async fn keep_claim(&self, id: DataPlaneId, claim: Claim, claimed_at: Instant) -> ClaimEnd {
        let lease = self.settings.claim_lease;
        let every = (lease / 3).max(Duration::from_millis(10));
        let mut held_until = claimed_at + lease;
        loop {
            sleep_until(held_until.min(Instant::now() + every)).await;
            let asked_at = Instant::now();
            let renewal = async {
                match claim {
                    Claim::Build => self.queue.renew_claim(&id, lease).await,
                    Claim::Reshape => self.queue.renew_reshape_claim(&id, lease).await,
                }
            };
            match timeout_at(held_until, renewal).await {
                Ok(Ok(ClaimRenewal::Held)) => held_until = asked_at + lease,
                Ok(Ok(ClaimRenewal::Ended)) => return ClaimEnd::Released,
                Ok(Ok(ClaimRenewal::TakenOver)) | Err(_) => return ClaimEnd::Lost,
                Ok(Err(error)) => {
                    warn!(data_plane_id = %id, %error, "renewing a claim failed, it is retried");
                    if Instant::now() >= held_until {
                        return ClaimEnd::Lost;
                    }
                }
            }
        }
    }

    async fn reshape_one(&self, data_plane: DataPlane) -> Outcome {
        let id = data_plane.id;
        let Some(shape) = data_plane.pending_shape else {
            return Outcome::Deferred;
        };

        info!(data_plane_id = %id, "reshaping a cluster");
        match self.provisioner.reshape(&id, &shape).await {
            Ok(capacity) => match self.queue.complete_reshape(&id, &shape, &capacity).await {
                Ok(true) => {
                    info!(data_plane_id = %id, "cluster reshaped");
                    Outcome::Provisioned
                }
                Ok(false) => {
                    warn!(data_plane_id = %id, "the pending shape changed while its cluster was reshaped");
                    Outcome::Deferred
                }
                Err(error) => {
                    error!(data_plane_id = %id, %error, "a reshaped cluster could not be recorded, it is reshaped again when the claim expires");
                    Outcome::Deferred
                }
            },
            Err(CoreError::Provision(error @ ProvisionError::ReshapeUnfinished { .. })) => {
                warn!(data_plane_id = %id, %error, "a reshape is not finished, it is tried again later");
                if let Err(failure) = self
                    .queue
                    .defer_reshape(&id, &error.to_string(), RESHAPE_RETRY_AFTER)
                    .await
                {
                    error!(data_plane_id = %id, error = %failure, "an unfinished reshape could not be recorded, it is tried again when the claim expires");
                }
                Outcome::Deferred
            }
            Err(error) => {
                let reason = readable_reason(&error, GENERIC_RESHAPE_FAILURE);
                warn!(data_plane_id = %id, %error, "reshaping a cluster failed");
                match self.queue.fail_reshape(&id, &reason).await {
                    Ok(_) => Outcome::Failed,
                    Err(failure) => {
                        error!(data_plane_id = %id, error = %failure, "a failed reshape could not be recorded");
                        Outcome::Deferred
                    }
                }
            }
        }
    }

    async fn confirm_deletion(&self, id: &DataPlaneId, report: &mut TeardownReport) {
        match self.queue.confirm_deleted(id).await {
            Ok(true) => {
                info!(data_plane_id = %id, "deployment on a released cluster marked deleted");
                report.confirmed += 1;
            }
            Ok(false) => {}
            Err(error) => {
                error!(
                    data_plane_id = %id,
                    %error,
                    "marking the deployment of a released cluster deleted failed, it is retried on the next pass"
                );
                report.retrying += 1;
            }
        }
    }

    async fn provision_one(&self, claimed: ClaimedCluster) -> Outcome {
        let ClaimedCluster {
            mut data_plane,
            target,
            resources,
        } = claimed;
        let id = data_plane.id;

        if let Err(error) = self.provisioner.deprovision(&id).await {
            error!(
                data_plane_id = %id,
                %error,
                "leftovers of an earlier attempt could not be released, provisioning waits for the claim to expire"
            );
            return Outcome::Deferred;
        }

        info!(data_plane_id = %id, "provisioning a cluster");
        let request = ProvisionRequest {
            data_plane_id: id,
            owner: data_plane.allocation.owner(),
            region: data_plane.region.clone(),
            minimum: resources,
            target,
        };

        match self.provisioner.provision(request).await {
            Ok(cluster) => {
                if !data_plane.provisioned(cluster) {
                    warn!(data_plane_id = %id, "the data plane left provisioning while its cluster was built");
                    return Outcome::Deferred;
                }
                match self.queue.complete(&data_plane).await {
                    Ok(true) => {
                        info!(data_plane_id = %id, "cluster provisioned, waiting for its first heartbeat");
                        Outcome::Provisioned
                    }
                    Ok(false) => {
                        warn!(data_plane_id = %id, "the data plane was failed or disabled while its cluster was built, the cluster is left to teardown");
                        Outcome::Deferred
                    }
                    Err(error) => {
                        error!(data_plane_id = %id, %error, "a provisioned cluster could not be recorded, it is rebuilt when the claim expires");
                        Outcome::Deferred
                    }
                }
            }
            Err(error) => {
                let reason = readable_reason(&error, GENERIC_FAILURE);
                warn!(data_plane_id = %id, %error, "provisioning a cluster failed");
                match self.queue.fail(&id, &reason).await {
                    Ok(true) => Outcome::Failed,
                    Ok(false) => {
                        error!(data_plane_id = %id, "a failed provisioning was not recorded: the data plane was no longer provisioning");
                        Outcome::Deferred
                    }
                    Err(failure) => {
                        error!(data_plane_id = %id, error = %failure, "a failed provisioning could not be recorded");
                        Outcome::Deferred
                    }
                }
            }
        }
    }

    async fn tear_down(&self, data_plane: &DataPlane) -> Result<(), CoreError> {
        let id = data_plane.id;

        self.queue.begin_teardown(&id).await?;
        self.identities.revoke(id).await?;
        self.provisioner.deprovision(&id).await?;

        if data_plane.status != DataPlaneStatus::Failed {
            self.queue.disable(&id).await?;
        }
        info!(data_plane_id = %id, "cluster released");
        Ok(())
    }
}

fn readable_reason(error: &CoreError, generic: &str) -> String {
    match error {
        CoreError::Provision(error) => error.to_string(),
        // What the store says names our own infrastructure.
        CoreError::Credential(CredentialError::Store(_)) => generic.to_string(),
        CoreError::Credential(error) => error.to_string(),
        CoreError::Profile(error) => error.to_string(),
        _ => generic.to_string(),
    }
}
