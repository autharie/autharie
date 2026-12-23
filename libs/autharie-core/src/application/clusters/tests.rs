use std::{
    io::Write,
    net::IpAddr,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        cloud_provider::{
            ControlPlaneKind, ControlPlaneOffer, ControlPlaneOfferId, Money, NodeType,
        },
        cluster_profile::{ClusterMode, ClusterProfile, Replication},
        credential::{CloudCredentialId, CredentialError},
        entities::DataPlane,
        herald_identity::{HeraldBinding, MintedHeraldIdentity},
        ports::HeraldIdentityProvisioner,
        provisioner::{
            ClusterProvisioner, ProvisionError, ProvisionRequest, ProvisionTarget,
            ProvisionedCluster,
        },
        shape::ClusterShape,
        value_objects::{
            Capacity, ClaimRenewal, DataPlaneAllocation, DataPlaneId, DataPlaneStatus,
            DeploymentResources, Region,
        },
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
};
use tracing_subscriber::fmt::MakeWriter;
use uuid::Uuid;

use super::{
    ClaimedCluster, ClusterQueue, ClusterWorker, ProvisionReport, ReshapeReport, TeardownReport,
    WorkerSettings,
};

const SECRET: &str = "SCW-SECRET-KEY-0123456789";

type Journal = Arc<Mutex<Vec<String>>>;
type RecordedRequest = (
    DataPlaneId,
    Option<OrganisationId>,
    Region,
    DeploymentResources,
);

fn profile() -> ClusterProfile {
    ClusterProfile::restore(
        ClusterMode::Standard,
        ControlPlaneOffer {
            id: ControlPlaneOfferId::new("kapsule"),
            kind: ControlPlaneKind::Mutualized,
            monthly_price: Money::new(0),
        },
        NodeType::new("PRO2-S"),
        2,
        4,
        Replication::new(2).expect("replicas"),
    )
    .expect("a valid profile")
}

fn customer_plane() -> DataPlane {
    DataPlane::new(
        DataPlaneAllocation::Customer {
            organisation_id: OrganisationId(Uuid::new_v4()),
            deployment_id: DeploymentId(Uuid::new_v4()),
            credential_id: CloudCredentialId(Uuid::new_v4()),
        },
        Region::new("fr-par"),
        Capacity::new(1, 1, 1).expect("capacity"),
    )
}

fn claimed(plane: DataPlane) -> ClaimedCluster {
    let DataPlaneAllocation::Customer {
        deployment_id,
        credential_id,
        ..
    } = plane.allocation
    else {
        unreachable!("a customer plane")
    };
    ClaimedCluster {
        data_plane: plane,
        target: ProvisionTarget::Customer {
            credential_id,
            profile: profile(),
            deployment_id,
        },
        resources: DeploymentResources::DEFAULT,
    }
}

fn launch_plane() -> DataPlane {
    DataPlane::to_build(
        DataPlaneAllocation::Shared,
        Region::new("fr-par"),
        Capacity::new(1, 1, 1)
            .and_then(|capacity| capacity.with_max_deployments(50))
            .expect("capacity"),
        ClusterBlueprint::Launch,
        launch_shape(),
    )
}

fn launch_shape() -> ClusterShape {
    ClusterShape::new("DEV1-M", 1, 3, 100).expect("a shape")
}

fn claimed_launch(plane: DataPlane) -> ClaimedCluster {
    ClaimedCluster {
        target: ProvisionTarget::Platform {
            provider: autharie_domain::dataplane::cloud_provider::Provider::Scaleway,
            blueprint: ClusterBlueprint::Launch,
            shape: plane.shape.clone().expect("a plane to build has a shape"),
        },
        data_plane: plane,
        resources: DeploymentResources::DEFAULT,
    }
}

fn built() -> ProvisionedCluster {
    ProvisionedCluster {
        herald: HeraldBinding {
            client_id: "herald-x".to_string(),
            subject: "sub-x".to_string(),
        },
        capacity: Capacity::new(8_000, 32_768, 20)
            .and_then(|capacity| capacity.with_max_deployments(50))
            .expect("capacity"),
        egress_address: Some(IpAddr::from([51, 15, 0, 7])),
        gateway_address: None,
    }
}

#[derive(Default)]
struct QueueState {
    claims: Vec<ClaimedCluster>,
    planes: Vec<DataPlane>,
    completed: Vec<DataPlane>,
    failed: Vec<(DataPlaneId, String)>,
    disabled: Vec<DataPlaneId>,
    teardown_attempts: Vec<DataPlaneId>,
    teardown_retries: Vec<Duration>,
    deleting: Vec<DataPlaneId>,
    confirmed: Vec<DataPlaneId>,
    confirmations_refused: u32,
    removable: Vec<DataPlaneId>,
    removal_failing: Vec<DataPlaneId>,
    removal_declined: Vec<DataPlaneId>,
    removed: Vec<DataPlaneId>,
    removable_listing_refused: bool,
    complete_applies: bool,
    failure_declined: bool,
    leases: Vec<Duration>,
    renewals: Vec<(DataPlaneId, Duration)>,
    reshape_renewals: Vec<(DataPlaneId, Duration)>,
    /// `None` stands for a database that does not answer.
    renewal: Option<Option<ClaimRenewal>>,
    silent: Vec<DataPlaneId>,
    silent_refused: bool,
    deadlines: Vec<Duration>,
    reshape_claims: Vec<DataPlane>,
    reshaped: Vec<(DataPlaneId, ClusterShape, Capacity)>,
    reshape_failed: Vec<(DataPlaneId, String)>,
    reshape_deferred: Vec<(DataPlaneId, String, Duration)>,
}

impl QueueState {
    fn answer_renewal(&self) -> Result<ClaimRenewal, CoreError> {
        self.renewal
            .unwrap_or(Some(ClaimRenewal::Held))
            .ok_or_else(|| CoreError::InternalError("database down".to_string()))
    }
}

#[derive(Clone)]
struct FakeQueue {
    state: Arc<Mutex<QueueState>>,
}

impl FakeQueue {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(QueueState {
                complete_applies: true,
                ..QueueState::default()
            })),
        }
    }

    fn with_claim(self, cluster: ClaimedCluster) -> Self {
        self.state.lock().expect("lock").claims.push(cluster);
        self
    }

    fn with_plane(self, plane: DataPlane) -> Self {
        self.state.lock().expect("lock").planes.push(plane);
        self
    }

    fn with_silent_plane(self, id: DataPlaneId) -> Self {
        self.state.lock().expect("lock").silent.push(id);
        self
    }

    fn failing_the_silent_sweep(self) -> Self {
        self.state.lock().expect("lock").silent_refused = true;
        self
    }

    fn deadlines(&self) -> Vec<Duration> {
        self.state.lock().expect("lock").deadlines.clone()
    }

    fn with_deleting_deployment(self, id: DataPlaneId) -> Self {
        self.state.lock().expect("lock").deleting.push(id);
        self
    }

    fn refusing_confirmations(self, times: u32) -> Self {
        self.state.lock().expect("lock").confirmations_refused = times;
        self
    }

    fn with_removable(self, id: DataPlaneId) -> Self {
        self.state.lock().expect("lock").removable.push(id);
        self
    }

    fn failing_to_remove(self, id: DataPlaneId) -> Self {
        self.state.lock().expect("lock").removal_failing.push(id);
        self
    }

    fn declining_to_remove(self, id: DataPlaneId) -> Self {
        self.state.lock().expect("lock").removal_declined.push(id);
        self
    }

    fn failing_the_removable_listing(self) -> Self {
        self.state.lock().expect("lock").removable_listing_refused = true;
        self
    }

    fn removed(&self) -> Vec<DataPlaneId> {
        self.state.lock().expect("lock").removed.clone()
    }

    fn confirmed(&self) -> Vec<DataPlaneId> {
        self.state.lock().expect("lock").confirmed.clone()
    }

    fn refusing_completion(self) -> Self {
        self.state.lock().expect("lock").complete_applies = false;
        self
    }

    fn declining_failures(self) -> Self {
        self.state.lock().expect("lock").failure_declined = true;
        self
    }

    fn completed(&self) -> Vec<DataPlane> {
        self.state.lock().expect("lock").completed.clone()
    }

    fn failed(&self) -> Vec<(DataPlaneId, String)> {
        self.state.lock().expect("lock").failed.clone()
    }

    fn disabled(&self) -> Vec<DataPlaneId> {
        self.state.lock().expect("lock").disabled.clone()
    }

    fn teardown_attempts(&self) -> Vec<DataPlaneId> {
        self.state.lock().expect("lock").teardown_attempts.clone()
    }

    fn teardown_retries(&self) -> Vec<Duration> {
        self.state.lock().expect("lock").teardown_retries.clone()
    }

    fn renewals(&self) -> Vec<(DataPlaneId, Duration)> {
        self.state.lock().expect("lock").renewals.clone()
    }

    fn reshape_renewals(&self) -> Vec<(DataPlaneId, Duration)> {
        self.state.lock().expect("lock").reshape_renewals.clone()
    }

    fn leases(&self) -> Vec<Duration> {
        self.state.lock().expect("lock").leases.clone()
    }

    fn with_reshape_claim(self, plane: DataPlane) -> Self {
        self.state.lock().expect("lock").reshape_claims.push(plane);
        self
    }

    fn reshaped(&self) -> Vec<(DataPlaneId, ClusterShape, Capacity)> {
        self.state.lock().expect("lock").reshaped.clone()
    }

    fn answering_renewals(self, renewal: Option<ClaimRenewal>) -> Self {
        self.state.lock().expect("lock").renewal = Some(renewal);
        self
    }

    fn reshape_deferred(&self) -> Vec<(DataPlaneId, String, Duration)> {
        self.state.lock().expect("lock").reshape_deferred.clone()
    }

    fn reshape_failed(&self) -> Vec<(DataPlaneId, String)> {
        self.state.lock().expect("lock").reshape_failed.clone()
    }
}

impl ClusterQueue for FakeQueue {
    async fn renew_claim(
        &self,
        id: &DataPlaneId,
        lease: Duration,
    ) -> Result<ClaimRenewal, CoreError> {
        let mut state = self.state.lock().expect("lock");
        state.renewals.push((*id, lease));
        state.answer_renewal()
    }

    async fn renew_reshape_claim(
        &self,
        id: &DataPlaneId,
        lease: Duration,
    ) -> Result<ClaimRenewal, CoreError> {
        let mut state = self.state.lock().expect("lock");
        state.reshape_renewals.push((*id, lease));
        state.answer_renewal()
    }

    async fn claim(&self, lease: Duration, _limit: u32) -> Result<Vec<ClaimedCluster>, CoreError> {
        let mut state = self.state.lock().expect("lock");
        state.leases.push(lease);
        Ok(std::mem::take(&mut state.claims))
    }

    async fn fail_silent(&self, silent_for: Duration) -> Result<Vec<DataPlaneId>, CoreError> {
        let mut state = self.state.lock().expect("lock");
        state.deadlines.push(silent_for);
        if state.silent_refused {
            return Err(CoreError::InternalError("database down".to_string()));
        }
        Ok(std::mem::take(&mut state.silent))
    }

    async fn complete(&self, data_plane: &DataPlane) -> Result<bool, CoreError> {
        let mut state = self.state.lock().expect("lock");
        if state.complete_applies {
            state.completed.push(data_plane.clone());
        }
        Ok(state.complete_applies)
    }

    async fn fail(&self, id: &DataPlaneId, reason: &str) -> Result<bool, CoreError> {
        let mut state = self.state.lock().expect("lock");
        if state.failure_declined {
            return Ok(false);
        }
        state.failed.push((*id, reason.to_string()));
        Ok(true)
    }

    async fn teardown_candidates(
        &self,
        retry_after: Duration,
        _limit: u32,
    ) -> Result<Vec<DataPlane>, CoreError> {
        let mut state = self.state.lock().expect("lock");
        state.teardown_retries.push(retry_after);
        Ok(state
            .planes
            .iter()
            .filter(|plane| plane.status != DataPlaneStatus::Disabled)
            .cloned()
            .collect())
    }

    async fn begin_teardown(&self, id: &DataPlaneId) -> Result<(), CoreError> {
        self.state.lock().expect("lock").teardown_attempts.push(*id);
        Ok(())
    }

    async fn disable(&self, id: &DataPlaneId) -> Result<bool, CoreError> {
        let mut state = self.state.lock().expect("lock");
        state.disabled.push(*id);
        for plane in state.planes.iter_mut().filter(|plane| plane.id == *id) {
            plane.disable();
        }
        Ok(true)
    }

    async fn awaiting_deletion(&self, _limit: u32) -> Result<Vec<DataPlaneId>, CoreError> {
        Ok(self.deletion_pending())
    }

    async fn removable(&self, _limit: u32) -> Result<Vec<DataPlaneId>, CoreError> {
        let state = self.state.lock().expect("lock");
        if state.removable_listing_refused {
            return Err(CoreError::InternalError("database down".to_string()));
        }
        Ok(state
            .removable
            .iter()
            .filter(|id| !state.removed.contains(id))
            .copied()
            .collect())
    }

    async fn remove_released(&self, id: &DataPlaneId) -> Result<bool, CoreError> {
        let mut state = self.state.lock().expect("lock");
        if state.removal_failing.contains(id) {
            return Err(CoreError::InternalError("database down".to_string()));
        }
        if state.removal_declined.contains(id) {
            return Ok(false);
        }
        state.removed.push(*id);
        Ok(true)
    }

    async fn claim_reshapes(
        &self,
        lease: Duration,
        _limit: u32,
    ) -> Result<Vec<DataPlane>, CoreError> {
        let mut state = self.state.lock().expect("lock");
        state.leases.push(lease);
        Ok(std::mem::take(&mut state.reshape_claims))
    }

    async fn complete_reshape(
        &self,
        id: &DataPlaneId,
        shape: &ClusterShape,
        capacity: &Capacity,
    ) -> Result<bool, CoreError> {
        self.state
            .lock()
            .expect("lock")
            .reshaped
            .push((*id, shape.clone(), *capacity));
        Ok(true)
    }

    async fn defer_reshape(
        &self,
        id: &DataPlaneId,
        reason: &str,
        retry_after: Duration,
    ) -> Result<bool, CoreError> {
        self.state.lock().expect("lock").reshape_deferred.push((
            *id,
            reason.to_string(),
            retry_after,
        ));
        Ok(true)
    }

    async fn fail_reshape(&self, id: &DataPlaneId, reason: &str) -> Result<bool, CoreError> {
        self.state
            .lock()
            .expect("lock")
            .reshape_failed
            .push((*id, reason.to_string()));
        Ok(true)
    }

    async fn confirm_deleted(&self, id: &DataPlaneId) -> Result<bool, CoreError> {
        let mut state = self.state.lock().expect("lock");
        if state.confirmations_refused > 0 {
            state.confirmations_refused -= 1;
            return Err(CoreError::InternalError("database down".to_string()));
        }
        let Some(position) = state.deleting.iter().position(|pending| pending == id) else {
            return Ok(false);
        };
        state.deleting.remove(position);
        state.confirmed.push(*id);
        Ok(true)
    }
}

impl FakeQueue {
    fn deletion_pending(&self) -> Vec<DataPlaneId> {
        let state = self.state.lock().expect("lock");
        state
            .planes
            .iter()
            .filter(|plane| {
                matches!(
                    plane.status,
                    DataPlaneStatus::Disabled | DataPlaneStatus::Failed
                ) && state.deleting.contains(&plane.id)
            })
            .map(|plane| plane.id)
            .collect()
    }
}

struct FakeProvisioner {
    journal: Journal,
    provision: Mutex<Vec<Result<ProvisionedCluster, CoreError>>>,
    deprovision: Mutex<Vec<Result<(), CoreError>>>,
    requests: Mutex<Vec<RecordedRequest>>,
    targets: Mutex<Vec<ProvisionTarget>>,
    reshape: Mutex<Vec<Result<Capacity, CoreError>>>,
    reshapes: Mutex<Vec<(DataPlaneId, ClusterShape)>>,
    takes: Mutex<Duration>,
}

impl FakeProvisioner {
    fn new(journal: &Journal) -> Self {
        Self {
            journal: journal.clone(),
            provision: Mutex::new(Vec::new()),
            deprovision: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
            targets: Mutex::new(Vec::new()),
            reshape: Mutex::new(Vec::new()),
            reshapes: Mutex::new(Vec::new()),
            takes: Mutex::new(Duration::ZERO),
        }
    }

    fn taking(self, duration: Duration) -> Self {
        *self.takes.lock().expect("lock") = duration;
        self
    }

    fn duration(&self) -> Duration {
        *self.takes.lock().expect("lock")
    }

    fn reshaping(self, outcome: Result<Capacity, CoreError>) -> Self {
        self.reshape.lock().expect("lock").push(outcome);
        self
    }

    fn provisioning(self, outcome: Result<ProvisionedCluster, CoreError>) -> Self {
        self.provision.lock().expect("lock").push(outcome);
        self
    }

    fn deprovisioning(self, outcome: Result<(), CoreError>) -> Self {
        self.deprovision.lock().expect("lock").push(outcome);
        self
    }
}

impl ClusterProvisioner for &FakeProvisioner {
    async fn provision(&self, request: ProvisionRequest) -> Result<ProvisionedCluster, CoreError> {
        tokio::time::sleep(self.duration()).await;
        self.journal.lock().expect("lock").push("provision".into());
        self.requests.lock().expect("lock").push((
            request.data_plane_id,
            request.owner,
            request.region.clone(),
            request.minimum,
        ));
        self.targets.lock().expect("lock").push(request.target);
        let mut outcomes = self.provision.lock().expect("lock");
        if outcomes.is_empty() {
            return Ok(built());
        }
        outcomes.remove(0)
    }

    async fn deprovision(&self, _id: &DataPlaneId) -> Result<(), CoreError> {
        self.journal
            .lock()
            .expect("lock")
            .push("deprovision".into());
        let mut outcomes = self.deprovision.lock().expect("lock");
        if outcomes.is_empty() {
            return Ok(());
        }
        outcomes.remove(0)
    }

    async fn resize(&self, _id: &DataPlaneId, _profile: &ClusterProfile) -> Result<(), CoreError> {
        Ok(())
    }

    async fn reshape(&self, id: &DataPlaneId, shape: &ClusterShape) -> Result<Capacity, CoreError> {
        tokio::time::sleep(self.duration()).await;
        self.journal.lock().expect("lock").push("reshape".into());
        self.reshapes
            .lock()
            .expect("lock")
            .push((*id, shape.clone()));
        let mut outcomes = self.reshape.lock().expect("lock");
        if outcomes.is_empty() {
            return Ok(built().capacity);
        }
        outcomes.remove(0)
    }
}

struct FakeIdentities {
    journal: Journal,
    refusing: Mutex<u32>,
}

impl FakeIdentities {
    fn new(journal: &Journal) -> Self {
        Self {
            journal: journal.clone(),
            refusing: Mutex::new(0),
        }
    }
}

impl HeraldIdentityProvisioner for &FakeIdentities {
    async fn mint(&self, _dataplane: DataPlaneId) -> Result<MintedHeraldIdentity, CoreError> {
        Err(CoreError::InternalError("not minted here".to_string()))
    }

    async fn revoke(&self, _dataplane: DataPlaneId) -> Result<(), CoreError> {
        self.journal.lock().expect("lock").push("revoke".into());
        let mut refusing = self.refusing.lock().expect("lock");
        if *refusing > 0 {
            *refusing -= 1;
            return Err(CoreError::InternalError("realm unreachable".to_string()));
        }
        Ok(())
    }
}

fn settings() -> WorkerSettings {
    WorkerSettings {
        claim_lease: Duration::from_secs(900),
        batch: 4,
        heartbeat_deadline: Duration::from_secs(1800),
        teardown_retry_after: Duration::from_secs(300),
    }
}

fn journal() -> Journal {
    Journal::default()
}

fn steps(journal: &Journal) -> Vec<String> {
    journal.lock().expect("lock").clone()
}

#[tokio::test]
async fn a_provisioned_cluster_gets_its_binding_and_capacity_and_stays_provisioning() {
    let journal = journal();
    let plane = customer_plane();
    let id = plane.id;
    let queue = FakeQueue::new().with_claim(claimed(plane));
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!(
        report,
        ProvisionReport {
            provisioned: 1,
            failed: 0,
            deferred: 0,
            silent: 0
        }
    );
    let completed = queue.completed();
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].id, id);
    assert_eq!(completed[0].status, DataPlaneStatus::Provisioning);
    assert_eq!(completed[0].herald, Some(built().herald));
    assert_eq!(completed[0].capacity, built().capacity);
    assert!(queue.failed().is_empty());
    assert_eq!(queue.leases(), vec![Duration::from_secs(900)]);
}

#[tokio::test]
async fn the_request_is_built_from_the_plane_and_the_deployment() {
    let journal = journal();
    let plane = customer_plane();
    let cluster = claimed(plane.clone());
    let queue = FakeQueue::new().with_claim(cluster.clone());
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue, &provisioner, &identities, settings());

    worker.provision_pending().await.expect("a pass");

    let requests = provisioner.requests.lock().expect("lock");
    assert_eq!(
        requests[0],
        (
            plane.id,
            plane.allocation.owner(),
            Region::new("fr-par"),
            DeploymentResources::DEFAULT
        )
    );
    assert_eq!(provisioner.targets.lock().expect("lock")[0], cluster.target);
}

/// @spec-offers-12
#[tokio::test]
async fn a_claimed_launch_plane_is_built_for_no_owner_and_ends_with_its_binding_capacity_and_egress_address()
 {
    let journal = journal();
    let plane = launch_plane();
    let id = plane.id;
    let queue = FakeQueue::new().with_claim(claimed_launch(plane));
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!(report.provisioned, 1);
    assert_eq!(
        provisioner.targets.lock().expect("lock")[0],
        ProvisionTarget::Platform {
            provider: autharie_domain::dataplane::cloud_provider::Provider::Scaleway,
            blueprint: ClusterBlueprint::Launch,
            shape: launch_shape(),
        }
    );
    assert_eq!(provisioner.requests.lock().expect("lock")[0].1, None);
    let completed = queue.completed();
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].id, id);
    assert_eq!(completed[0].herald, Some(built().herald));
    assert_eq!(completed[0].capacity, built().capacity);
    assert_eq!(completed[0].capacity.max_deployments(), Some(50));
    assert_eq!(completed[0].egress_address, built().egress_address);
}

#[tokio::test]
async fn a_failing_launch_build_fails_the_plane_with_the_error_text() {
    let journal = journal();
    let plane = launch_plane();
    let id = plane.id;
    let queue = FakeQueue::new().with_claim(claimed_launch(plane));
    let provisioner = FakeProvisioner::new(&journal)
        .provisioning(Err(ProvisionError::NodePoolNeverConverged.into()));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!(report.failed, 1);
    assert_eq!(
        queue.failed(),
        vec![(id, ProvisionError::NodePoolNeverConverged.to_string())]
    );
    assert!(queue.completed().is_empty());
}

#[tokio::test]
async fn a_failure_no_plane_recorded_is_not_counted_as_failed() {
    let journal = journal();
    let queue = FakeQueue::new()
        .with_claim(claimed_launch(launch_plane()))
        .declining_failures();
    let provisioner = FakeProvisioner::new(&journal)
        .provisioning(Err(ProvisionError::NodePoolNeverConverged.into()));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!((report.failed, report.deferred), (0, 1));
}

#[tokio::test]
async fn leftovers_of_an_earlier_attempt_are_released_before_building_again() {
    let journal = journal();
    let queue = FakeQueue::new().with_claim(claimed(customer_plane()));
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue, &provisioner, &identities, settings());

    worker.provision_pending().await.expect("a pass");

    assert_eq!(steps(&journal), vec!["deprovision", "provision"]);
}

#[tokio::test]
async fn leftovers_that_cannot_be_released_defer_the_plane_without_failing_it() {
    let journal = journal();
    let queue = FakeQueue::new().with_claim(claimed(customer_plane()));
    let provisioner = FakeProvisioner::new(&journal)
        .deprovisioning(Err(CoreError::InternalError("api down".to_string())));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!(report.deferred, 1);
    assert_eq!(steps(&journal), vec!["deprovision"]);
    assert!(queue.failed().is_empty());
    assert!(queue.completed().is_empty());
}

#[tokio::test]
async fn each_provision_error_ends_as_a_failed_plane_with_its_readable_reason_spec_ccp_11() {
    let cases = [
        ProvisionError::QuotaExceeded,
        ProvisionError::RegionUnavailable,
        ProvisionError::NodePoolNeverConverged,
        ProvisionError::CredentialRejected,
        ProvisionError::Provider(
            "scaleway could not create the node pool: it answered 400: no such node type".into(),
        ),
    ];

    for error in cases {
        let journal = journal();
        let plane = customer_plane();
        let id = plane.id;
        let queue = FakeQueue::new().with_claim(claimed(plane));
        let provisioner = FakeProvisioner::new(&journal).provisioning(Err(error.clone().into()));
        let identities = FakeIdentities::new(&journal);
        let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

        let report = worker.provision_pending().await.expect("a pass");

        assert_eq!(report.failed, 1, "{error}");
        assert_eq!(queue.failed(), vec![(id, error.to_string())]);
        assert!(queue.completed().is_empty());
    }
}

#[tokio::test]
async fn a_credential_the_store_cannot_find_is_said_plainly() {
    let journal = journal();
    let plane = customer_plane();
    let credential = CloudCredentialId(Uuid::new_v4());
    let queue = FakeQueue::new().with_claim(claimed(plane));
    let provisioner = FakeProvisioner::new(&journal)
        .provisioning(Err(CredentialError::NotFound { id: credential }.into()));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    worker.provision_pending().await.expect("a pass");

    assert_eq!(
        queue.failed()[0].1,
        format!("credential {credential} does not exist")
    );
}

#[tokio::test]
async fn an_untyped_failure_never_reaches_the_reason_verbatim() {
    let journal = journal();
    let queue = FakeQueue::new().with_claim(claimed(customer_plane()));
    let provisioner = FakeProvisioner::new(&journal)
        .provisioning(Err(CoreError::InternalError(format!("helm said {SECRET}"))));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    worker.provision_pending().await.expect("a pass");

    let reason = &queue.failed()[0].1;
    assert!(!reason.contains(SECRET));
    assert_eq!(
        reason,
        "the cluster could not be created because of an internal error"
    );
}

#[tokio::test]
async fn a_plane_failed_or_disabled_meanwhile_is_left_as_it_is() {
    let journal = journal();
    let queue = FakeQueue::new()
        .with_claim(claimed(customer_plane()))
        .refusing_completion();
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!(report.deferred, 1);
    assert!(queue.completed().is_empty());
    assert!(queue.failed().is_empty());
}

fn deleted_plane_with_herald() -> DataPlane {
    let mut plane = customer_plane();
    plane.herald = Some(built().herald);
    plane
}

#[tokio::test]
async fn teardown_releases_the_cluster_revokes_the_identity_and_disables_the_plane_spec_ccp_13() {
    let journal = journal();
    let plane = deleted_plane_with_herald();
    let id = plane.id;
    let queue = FakeQueue::new().with_plane(plane);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let first = worker.teardown_released().await.expect("a pass");

    assert_eq!(
        first,
        TeardownReport {
            released: 1,
            retrying: 0,
            confirmed: 0,
            removed: 0
        }
    );
    assert_eq!(steps(&journal), vec!["revoke", "deprovision"]);
    assert_eq!(queue.disabled(), vec![id]);
}

#[tokio::test]
async fn a_second_teardown_pass_does_nothing_spec_ccp_14() {
    let journal = journal();
    let queue = FakeQueue::new().with_plane(deleted_plane_with_herald());
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());
    worker.teardown_released().await.expect("a pass");
    let before = steps(&journal);

    let second = worker.teardown_released().await.expect("a pass");

    assert_eq!(second, TeardownReport::default());
    assert_eq!(steps(&journal), before);
    assert_eq!(queue.disabled().len(), 1);
}

#[tokio::test]
async fn a_plane_without_a_recorded_binding_is_still_revoked_for_an_orphaned_identity() {
    let journal = journal();
    let queue = FakeQueue::new().with_plane(customer_plane());
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue, &provisioner, &identities, settings());

    worker.teardown_released().await.expect("a pass");

    assert_eq!(steps(&journal), vec!["revoke", "deprovision"]);
}

#[tokio::test]
async fn a_failing_teardown_keeps_the_plane_and_is_retried() {
    let journal = journal();
    let plane = deleted_plane_with_herald();
    let id = plane.id;
    let queue = FakeQueue::new().with_plane(plane);
    let provisioner = FakeProvisioner::new(&journal)
        .deprovisioning(Err(CoreError::InternalError("api down".to_string())));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let first = worker.teardown_released().await.expect("a pass");

    assert_eq!(
        first,
        TeardownReport {
            released: 0,
            retrying: 1,
            confirmed: 0,
            removed: 0
        }
    );
    assert!(queue.disabled().is_empty());

    let second = worker.teardown_released().await.expect("a pass");

    assert_eq!(
        second,
        TeardownReport {
            released: 1,
            retrying: 0,
            confirmed: 0,
            removed: 0
        }
    );
    assert_eq!(queue.disabled(), vec![id]);
    assert_eq!(
        queue.teardown_attempts(),
        vec![id, id],
        "a failed attempt counts as much as a successful one"
    );
    assert_eq!(
        queue.teardown_retries(),
        vec![Duration::from_secs(300); 2],
        "the listing leaves out the planes attempted since"
    );
}

#[tokio::test]
async fn a_revocation_that_fails_stops_the_teardown_before_the_plane_is_disabled() {
    let journal = journal();
    let queue = FakeQueue::new().with_plane(deleted_plane_with_herald());
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    *identities.refusing.lock().expect("lock") = 1;
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.teardown_released().await.expect("a pass");

    assert_eq!(report.retrying, 1);
    assert!(queue.disabled().is_empty());
}

#[tokio::test]
async fn a_failed_plane_is_released_but_keeps_its_failed_status_and_reason() {
    let journal = journal();
    let mut plane = customer_plane();
    plane.fail("the provider quota in this account does not allow this cluster");
    let queue = FakeQueue::new().with_plane(plane);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.teardown_released().await.expect("a pass");

    assert_eq!(report.released, 1);
    assert_eq!(steps(&journal), vec!["revoke", "deprovision"]);
    assert!(queue.disabled().is_empty());
}

#[tokio::test]
async fn a_released_cluster_marks_its_deployment_deleted_and_a_second_pass_does_nothing() {
    let journal = journal();
    let plane = deleted_plane_with_herald();
    let id = plane.id;
    let queue = FakeQueue::new()
        .with_plane(plane)
        .with_deleting_deployment(id);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let first = worker.teardown_released().await.expect("a pass");
    let second = worker.teardown_released().await.expect("a pass");

    assert_eq!(
        first,
        TeardownReport {
            released: 1,
            retrying: 0,
            confirmed: 1,
            removed: 0
        }
    );
    assert_eq!(second, TeardownReport::default());
    assert_eq!(queue.confirmed(), vec![id]);
}

#[tokio::test]
async fn a_failed_plane_whose_deployment_was_deleted_ends_deleted_too() {
    let journal = journal();
    let mut plane = customer_plane();
    plane.fail("the provider quota in this account does not allow this cluster");
    let id = plane.id;
    let queue = FakeQueue::new()
        .with_plane(plane)
        .with_deleting_deployment(id);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    worker.teardown_released().await.expect("a pass");

    assert_eq!(queue.confirmed(), vec![id]);
}

#[tokio::test]
async fn a_failed_status_update_is_retried_alone_after_the_teardown_stays_done() {
    let journal = journal();
    let plane = deleted_plane_with_herald();
    let id = plane.id;
    let queue = FakeQueue::new()
        .with_plane(plane)
        .with_deleting_deployment(id)
        .refusing_confirmations(1);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let first = worker.teardown_released().await.expect("a pass");
    let after_first = steps(&journal);

    assert_eq!(first.released, 1);
    assert_eq!(first.retrying, 1);
    assert!(queue.confirmed().is_empty());
    assert_eq!(queue.disabled(), vec![id]);

    let second = worker.teardown_released().await.expect("a pass");

    assert_eq!(
        second,
        TeardownReport {
            released: 0,
            retrying: 0,
            confirmed: 1,
            removed: 0
        }
    );
    assert_eq!(steps(&journal), after_first);
    assert_eq!(queue.confirmed(), vec![id]);
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// One subscriber for the whole test binary. A scoped one (`set_default`)
/// misses events when other tests register the same callsites on other
/// threads at the same time, so the test reads the lines of its own planes
/// out of a shared capture instead.
fn captured_logs() -> &'static Capture {
    static CAPTURE: OnceLock<Capture> = OnceLock::new();
    CAPTURE.get_or_init(|| {
        let capture = Capture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::set_global_default(subscriber).ok();
        capture
    })
}

fn lines_about(capture: &Capture, planes: &[DataPlaneId]) -> String {
    let logs = String::from_utf8(capture.0.lock().expect("lock").clone()).expect("utf8 logs");
    logs.lines()
        .filter(|line| planes.iter().any(|id| line.contains(&id.0.to_string())))
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn the_worker_logs_what_happened_and_never_a_secret() {
    let capture = captured_logs();

    let journal = journal();
    let claimed_plane = customer_plane();
    let deleted_plane = deleted_plane_with_herald();
    let planes = [claimed_plane.id, deleted_plane.id];
    let queue = FakeQueue::new()
        .with_claim(claimed(claimed_plane))
        .with_plane(deleted_plane);
    let provisioner = FakeProvisioner::new(&journal)
        .provisioning(Err(ProvisionError::CredentialRejected.into()))
        .deprovisioning(Ok(()))
        .deprovisioning(Err(CoreError::InternalError("api down".to_string())));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue, &provisioner, &identities, settings());

    worker.provision_pending().await.expect("a pass");
    worker.teardown_released().await.expect("a pass");

    let logs = lines_about(capture, &planes);
    assert!(logs.contains("provisioning a cluster failed"), "{logs}");
    assert!(
        logs.contains("the provider rejected the credential"),
        "{logs}"
    );
    assert!(logs.contains("tearing a cluster down failed"), "{logs}");
    assert!(!logs.contains(SECRET));
}

#[tokio::test]
async fn a_pass_fails_the_silent_planes_and_counts_them() {
    let journal = journal();
    let silent = DataPlaneId(Uuid::new_v4());
    let queue = FakeQueue::new().with_silent_plane(silent);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!(
        report,
        ProvisionReport {
            silent: 1,
            ..ProvisionReport::default()
        }
    );
    assert_eq!(queue.deadlines(), vec![Duration::from_secs(1800)]);
}

#[tokio::test]
async fn a_failing_silent_sweep_does_not_stop_the_claim() {
    let journal = journal();
    let queue = FakeQueue::new()
        .failing_the_silent_sweep()
        .with_claim(claimed(customer_plane()));
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!(
        report,
        ProvisionReport {
            provisioned: 1,
            ..ProvisionReport::default()
        }
    );
    assert_eq!(queue.completed().len(), 1);
}

fn reshaped_plane(blueprint: ClusterBlueprint, pending: ClusterShape) -> DataPlane {
    let mut plane = DataPlane::to_build(
        match blueprint {
            ClusterBlueprint::Launch => DataPlaneAllocation::Shared,
            ClusterBlueprint::Starter | ClusterBlueprint::Dev => DataPlaneAllocation::Exclusive {
                organisation_id: OrganisationId(Uuid::new_v4()),
                deployment_id: DeploymentId(Uuid::new_v4()),
            },
        },
        Region::new("fr-par"),
        Capacity::new(1, 1, 1).expect("capacity"),
        blueprint,
        ClusterShape::new("DEV1-M", 1, 2, 100).expect("a shape"),
    );
    plane.status = DataPlaneStatus::Active;
    plane.request_reshape(pending).expect("an active plane");
    plane
}

/// @spec-shape-8
#[tokio::test]
async fn a_claimed_pending_shape_is_applied_by_the_provisioner_and_recorded_with_its_capacity() {
    let journal = journal();
    let pending = ClusterShape::new("DEV1-M", 1, 3, 100).expect("a shape");
    let plane = reshaped_plane(ClusterBlueprint::Launch, pending.clone());
    let id = plane.id;
    let queue = FakeQueue::new().with_reshape_claim(plane);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.reshape_pending().await.expect("a pass");

    assert_eq!(
        report,
        ReshapeReport {
            reshaped: 1,
            failed: 0,
            deferred: 0
        }
    );
    assert_eq!(
        *provisioner.reshapes.lock().expect("lock"),
        vec![(id, pending.clone())]
    );
    assert_eq!(queue.reshaped(), vec![(id, pending, built().capacity)]);
    assert!(queue.reshape_failed().is_empty());
    assert_eq!(queue.leases(), vec![Duration::from_secs(900)]);
}

/// @spec-shape-10
#[tokio::test]
async fn a_reshape_that_fails_clears_the_pending_shape_with_a_readable_reason() {
    let journal = journal();
    let pending = ClusterShape::new("DEV1-L", 1, 3, 100).expect("a shape");
    let plane = reshaped_plane(ClusterBlueprint::Launch, pending);
    let id = plane.id;
    let queue = FakeQueue::new().with_reshape_claim(plane);
    let provisioner = FakeProvisioner::new(&journal)
        .reshaping(Err(ProvisionError::NodePoolNeverConverged.into()));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.reshape_pending().await.expect("a pass");

    assert_eq!(report.failed, 1);
    assert_eq!(report.reshaped, 0);
    assert!(queue.reshaped().is_empty());
    assert_eq!(
        queue.reshape_failed(),
        vec![(id, "the node pool never became ready".to_string())]
    );
}

/// @spec-shape-19
#[tokio::test]
async fn an_unfinished_reshape_keeps_its_pending_shape_for_another_attempt() {
    let journal = journal();
    let pending = ClusterShape::new("DEV1-L", 1, 3, 100).expect("a shape");
    let plane = reshaped_plane(ClusterBlueprint::Launch, pending);
    let id = plane.id;
    let queue = FakeQueue::new().with_reshape_claim(plane);
    let provisioner =
        FakeProvisioner::new(&journal).reshaping(Err(ProvisionError::ReshapeUnfinished {
            reason: "the node pool never became ready".to_string(),
        }
        .into()));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.reshape_pending().await.expect("a pass");

    assert_eq!(report.reshaped, 0);
    assert!(queue.reshape_failed().is_empty());
    assert_eq!(
        queue.reshape_deferred(),
        vec![(
            id,
            "the cluster is not fully reshaped yet: the node pool never became ready".to_string(),
            Duration::from_secs(3600)
        )]
    );
}

#[tokio::test]
async fn a_failing_credential_store_is_never_quoted() {
    let journal = journal();
    let plane = reshaped_plane(
        ClusterBlueprint::Launch,
        ClusterShape::new("DEV1-M", 1, 3, 100).expect("a shape"),
    );
    let queue = FakeQueue::new().with_reshape_claim(plane);
    let provisioner = FakeProvisioner::new(&journal).reshaping(Err(CredentialError::Store(
        "http://openbao.internal:8200 is sealed".to_string(),
    )
    .into()));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    worker.reshape_pending().await.expect("a pass");

    assert_eq!(
        queue.reshape_failed()[0].1,
        "the cluster could not be reshaped because of an internal error"
    );
}

#[tokio::test]
async fn a_reshape_the_provider_refuses_is_stored_with_what_it_refused() {
    let journal = journal();
    let plane = reshaped_plane(
        ClusterBlueprint::Launch,
        ClusterShape::new("GPU-3070-S", 1, 3, 100).expect("a shape"),
    );
    let id = plane.id;
    let queue = FakeQueue::new().with_reshape_claim(plane);
    let refusal = "scaleway could not create the node pool: it answered 400: node type GPU-3070-S is not available";
    let provisioner = FakeProvisioner::new(&journal)
        .reshaping(Err(ProvisionError::Provider(refusal.to_string()).into()));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    worker.reshape_pending().await.expect("a pass");

    assert_eq!(queue.reshape_failed(), vec![(id, refusal.to_string())]);
}

#[tokio::test]
async fn an_unreadable_reshape_failure_is_stored_as_a_generic_reason() {
    let journal = journal();
    let plane = reshaped_plane(
        ClusterBlueprint::Launch,
        ClusterShape::new("DEV1-M", 1, 3, 100).expect("a shape"),
    );
    let queue = FakeQueue::new().with_reshape_claim(plane);
    let provisioner = FakeProvisioner::new(&journal).reshaping(Err(CoreError::InternalError(
        "token SCW-SECRET-KEY-0123456789 rejected".to_string(),
    )));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    worker.reshape_pending().await.expect("a pass");

    let failed = queue.reshape_failed();
    assert_eq!(
        failed[0].1,
        "the cluster could not be reshaped because of an internal error"
    );
    assert!(!failed[0].1.contains(SECRET));
}

/// @spec-shape-13
#[tokio::test]
async fn an_active_starter_plane_is_reshaped_like_a_launch_plane() {
    let journal = journal();
    let pending = ClusterShape::new("DEV1-M", 2, 3, 40).expect("a shape");
    let plane = reshaped_plane(ClusterBlueprint::Starter, pending.clone());
    let id = plane.id;
    let queue = FakeQueue::new().with_reshape_claim(plane);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.reshape_pending().await.expect("a pass");

    assert_eq!(report.reshaped, 1);
    assert_eq!(queue.reshaped(), vec![(id, pending, built().capacity)]);
}

#[tokio::test]
async fn a_released_plane_of_a_deleted_deployment_is_removed_after_its_deployment_is_confirmed() {
    let journal = journal();
    let plane = deleted_plane_with_herald();
    let id = plane.id;
    let queue = FakeQueue::new()
        .with_plane(plane)
        .with_deleting_deployment(id)
        .with_removable(id);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.teardown_released().await.expect("a pass");

    assert_eq!(
        report,
        TeardownReport {
            released: 1,
            retrying: 0,
            confirmed: 1,
            removed: 1
        }
    );
    assert_eq!(queue.confirmed(), vec![id]);
    assert_eq!(queue.removed(), vec![id]);
}

#[tokio::test]
async fn a_leftover_plane_listed_as_removable_is_removed_without_a_teardown() {
    let journal = journal();
    let id = customer_plane().id;
    let queue = FakeQueue::new().with_removable(id);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.teardown_released().await.expect("a pass");

    assert_eq!(report.released, 0);
    assert_eq!(report.removed, 1);
    assert!(steps(&journal).is_empty());
    assert_eq!(queue.removed(), vec![id]);
}

#[tokio::test]
async fn a_plane_the_queue_declines_to_remove_is_left_and_not_counted() {
    let journal = journal();
    let id = customer_plane().id;
    let queue = FakeQueue::new().with_removable(id).declining_to_remove(id);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.teardown_released().await.expect("a pass");

    assert_eq!(report, TeardownReport::default());
    assert!(queue.removed().is_empty());
}

#[tokio::test]
async fn one_plane_failing_to_be_removed_does_not_stop_the_others() {
    let journal = journal();
    let failing = customer_plane().id;
    let healthy = customer_plane().id;
    let queue = FakeQueue::new()
        .with_removable(failing)
        .with_removable(healthy)
        .failing_to_remove(failing);
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, settings());

    let report = worker.teardown_released().await.expect("a pass");

    assert_eq!(report.removed, 1);
    assert_eq!(report.retrying, 1);
    assert_eq!(queue.removed(), vec![healthy]);
}

#[tokio::test]
async fn a_failing_removable_listing_does_not_fail_the_pass() {
    let journal = journal();
    let queue = FakeQueue::new().failing_the_removable_listing();
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue, &provisioner, &identities, settings());

    let report = worker.teardown_released().await.expect("a pass");

    assert_eq!(report.retrying, 1);
    assert_eq!(report.removed, 0);
}

fn short_lease() -> WorkerSettings {
    WorkerSettings {
        claim_lease: Duration::from_millis(60),
        ..settings()
    }
}

#[tokio::test(start_paused = true)]
async fn a_build_renews_its_claim_while_it_runs() {
    let journal = journal();
    let plane = customer_plane();
    let id = plane.id;
    let queue = FakeQueue::new().with_claim(claimed(plane));
    let provisioner = FakeProvisioner::new(&journal).taking(Duration::from_millis(150));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, short_lease());

    let report = worker.provision_pending().await.expect("a pass");

    assert_eq!(report.provisioned, 1);
    let renewals = queue.renewals();
    assert!(renewals.len() >= 2, "renewed {} times", renewals.len());
    assert!(
        renewals
            .iter()
            .all(|renewal| *renewal == (id, Duration::from_millis(60)))
    );
}

#[tokio::test(start_paused = true)]
async fn a_quick_build_does_not_renew_its_claim() {
    let journal = journal();
    let queue = FakeQueue::new().with_claim(claimed(customer_plane()));
    let provisioner = FakeProvisioner::new(&journal);
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, short_lease());

    worker.provision_pending().await.expect("a pass");

    assert!(queue.renewals().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_reshape_renews_its_claim_while_it_runs() {
    let journal = journal();
    let plane = reshaped_plane(
        ClusterBlueprint::Launch,
        ClusterShape::new("DEV1-L", 1, 3, 100).expect("a shape"),
    );
    let id = plane.id;
    let queue = FakeQueue::new().with_reshape_claim(plane);
    let provisioner = FakeProvisioner::new(&journal).taking(Duration::from_millis(150));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, short_lease());

    worker.reshape_pending().await.expect("a pass");

    let renewals = queue.reshape_renewals();
    assert!(renewals.len() >= 2, "renewed {} times", renewals.len());
    assert!(renewals.iter().all(|(renewed, _)| *renewed == id));
    assert!(queue.renewals().is_empty());
}

async fn build_under(renewal: Option<ClaimRenewal>) -> (ProvisionReport, FakeQueue) {
    let journal = journal();
    let queue = FakeQueue::new()
        .with_claim(claimed(customer_plane()))
        .answering_renewals(renewal);
    let provisioner = FakeProvisioner::new(&journal).taking(Duration::from_millis(150));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, short_lease());

    let report = worker.provision_pending().await.expect("a pass");
    (report, queue)
}

#[tokio::test(start_paused = true)]
async fn a_build_stops_when_another_worker_took_its_plane() {
    let (report, queue) = build_under(Some(ClaimRenewal::TakenOver)).await;

    assert_eq!((report.provisioned, report.deferred), (0, 1));
    assert_eq!(queue.renewals().len(), 1);
    assert!(queue.completed().is_empty());
    assert!(queue.failed().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_build_stops_once_its_claim_could_not_be_renewed_for_a_whole_lease() {
    let (report, queue) = build_under(None).await;

    assert_eq!((report.provisioned, report.deferred), (0, 1));
    assert!(queue.completed().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_build_goes_on_when_its_claim_ended_without_another_worker() {
    let (report, queue) = build_under(Some(ClaimRenewal::Ended)).await;

    assert_eq!(report.provisioned, 1);
    assert_eq!(queue.renewals().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_reshape_stops_when_another_worker_took_its_plane() {
    let journal = journal();
    let plane = reshaped_plane(
        ClusterBlueprint::Launch,
        ClusterShape::new("DEV1-L", 1, 3, 100).expect("a shape"),
    );
    let queue = FakeQueue::new()
        .with_reshape_claim(plane)
        .answering_renewals(Some(ClaimRenewal::TakenOver));
    let provisioner = FakeProvisioner::new(&journal).taking(Duration::from_millis(150));
    let identities = FakeIdentities::new(&journal);
    let worker = ClusterWorker::new(queue.clone(), &provisioner, &identities, short_lease());

    let report = worker.reshape_pending().await.expect("a pass");

    assert_eq!(report.reshaped, 0);
    assert!(queue.reshaped().is_empty());
    assert!(queue.reshape_failed().is_empty());
}

#[test]
fn a_claim_lasts_minutes_not_the_length_of_a_build() {
    assert_eq!(
        WorkerSettings::default().claim_lease,
        Duration::from_secs(180)
    );
}
