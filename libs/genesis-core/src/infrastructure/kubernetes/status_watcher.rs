use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use autharie_crds::v1alpha::identity_instance::{
    IdentityInstance, IdentityInstanceStatus, Settled,
};
use autharie_crds::v1alpha::identity_instance_upgrade::IdentityInstanceUpgrade;
use k8s_openapi::api::core::v1::Secret;
use kube::runtime::watcher::Event;
use kube::runtime::{WatchStreamExt, watcher};
use kube::{Api, Client};
use std::collections::BTreeMap;
use tokio_stream::{Stream, StreamExt};
use tracing::{info, warn};
use uuid::Uuid;

use crate::domain::entities::identity_instance::{
    IdentityInstanceRef, InFlightUpgrade, UpgradeConclusion,
};
use crate::domain::entities::outcome::DeploymentOutcomeReport;
use crate::domain::error::GenesisError;
use crate::domain::ports::{
    AgentsOutcomePublisher, IamOutcomePublisher, IamPort, IamResultsPort, IdentityInstancePort,
    OutcomePublisher, SmtpOutcomePublisher, WebhookOutcomePublisher,
};
use crate::infrastructure::kubernetes::agents_status::{
    AgentsTracker, Observation as AgentsObservation, build_report as build_agents_report,
};
use crate::infrastructure::kubernetes::dump_restore_status::{
    report_for as dump_restore_report, settle as settle_dump_restore,
};
use crate::infrastructure::kubernetes::iam_status::{IamTracker, finished, settle};
use crate::infrastructure::kubernetes::identity_instance_upgrade::observed as observed_upgrade;
use crate::infrastructure::kubernetes::smtp_status::{
    Observation as SmtpObservation, SmtpTracker, build_report as build_smtp_report,
};
use crate::infrastructure::kubernetes::webhook_status::{
    Observation, WebhookTracker, build_report,
};
use crate::infrastructure::kubernetes::webhooks::{
    patch_requests, secrets_secret_name, without_requests,
};

/// Watches `IdentityInstance` resources and reports what the operator decided.
///
/// The operator is the only component that knows whether a deployment came up:
/// it writes `phase` and `ready` after reconciling a database, a migration, a
/// Deployment and an Ingress. It has no control plane client, and giving it one
/// would put credentials in a third component.
///
/// So Genesis watches instead. It already holds a Kubernetes client and an
/// outcome publisher, which makes it the component that can carry this without
/// gaining anything new -- the same argument that put the outcome path through
/// the broker in the first place.
///
/// How long an unchanged status stays quiet before being reported again.
///
/// This is what makes the watcher converge rather than fire once. Publishing a
/// report is not delivering it, and a status that went missing downstream would
/// otherwise stay wrong until something else happened to that deployment.
const REPORT_AGAIN_AFTER: Duration = Duration::from_secs(300);

/// Reports only what the operator wrote. `Running` with `ready` is a deployment
/// serving traffic; `Failed` is the operator saying it gave up. Neither is
/// inferred from a timeout, which is why this needs no policy about when to
/// declare a deployment lost.
pub struct IdentityInstanceStatusWatcher<W, I> {
    client: Client,
    outcomes: Arc<dyn OutcomePublisher>,
    webhook_outcomes: Arc<W>,
    iam: Arc<I>,
    instances: Arc<dyn IdentityInstancePort>,
}

impl<
    W: WebhookOutcomePublisher + AgentsOutcomePublisher + SmtpOutcomePublisher + IamOutcomePublisher,
    I: IamPort + IamResultsPort,
> IdentityInstanceStatusWatcher<W, I>
{
    pub fn new(
        client: Client,
        outcomes: Arc<dyn OutcomePublisher>,
        webhook_outcomes: Arc<W>,
        iam: Arc<I>,
        instances: Arc<dyn IdentityInstancePort>,
    ) -> Self {
        Self {
            client,
            outcomes,
            webhook_outcomes,
            iam,
            instances,
        }
    }

    /// Sent once: there is no later event about an instance that is gone.
    /// Herald reports a deletion the control plane is still waiting for, so a
    /// report lost here arrives late rather than never.
    async fn report_gone(&self, deployment_id: Uuid) {
        info!(%deployment_id, "the instance is gone");
        if let Err(err) = self
            .outcomes
            .publish(DeploymentOutcomeReport::deleted(deployment_id))
            .await
        {
            warn!(%err, %deployment_id, "failed to publish a deletion");
        }
    }

    async fn report_dump_restore(&self, instance: &IdentityInstance, deployment_id: Uuid) {
        let (Some(name), Some(namespace)) = (
            instance.metadata.name.as_deref(),
            instance.metadata.namespace.as_deref(),
        ) else {
            return;
        };
        let Some(report) = dump_restore_report(deployment_id, instance) else {
            return;
        };

        let reference = IdentityInstanceRef {
            name: name.to_string(),
            namespace: namespace.to_string(),
        };
        settle_dump_restore(
            self.outcomes.as_ref(),
            self.instances.as_ref(),
            &reference,
            report,
        )
        .await;
    }

    async fn report_iam(
        &self,
        instance: &IdentityInstance,
        deployment_id: Uuid,
        tracker: &mut IamTracker,
    ) {
        let (Some(name), Some(namespace)) = (
            instance.metadata.name.as_deref(),
            instance.metadata.namespace.as_deref(),
        ) else {
            return;
        };

        tracker.retain_asked(deployment_id, &instance.spec.iam_requests);

        let ready = finished(&instance.spec.iam_requests, instance.status.as_ref());
        if ready.is_empty() {
            return;
        }

        let reference = IdentityInstanceRef {
            name: name.to_string(),
            namespace: namespace.to_string(),
        };
        settle(
            self.iam.as_ref(),
            self.webhook_outcomes.as_ref(),
            &reference,
            deployment_id,
            &ready,
            tracker,
        )
        .await;
    }

    async fn report_webhooks(
        &self,
        instance: &IdentityInstance,
        deployment_id: Uuid,
        tracker: &mut WebhookTracker,
    ) {
        let (Some(name), Some(namespace)) = (
            instance.metadata.name.as_deref(),
            instance.metadata.namespace.as_deref(),
        ) else {
            return;
        };

        let observation = Observation::of(instance.status.as_ref());

        if tracker.is_due(deployment_id, &observation) {
            let secret_values = if tracker.needs_secrets(deployment_id, &observation) {
                self.read_secrets(name, namespace).await
            } else {
                BTreeMap::new()
            };

            let report = build_report(
                deployment_id,
                instance.spec.webhooks_revision,
                &observation,
                tracker,
                &secret_values,
            );

            match self.webhook_outcomes.publish_webhooks(&report).await {
                Ok(()) => tracker.record(deployment_id, observation, &report),
                Err(err) => {
                    warn!(%err, %deployment_id, "failed to publish a webhooks outcome");
                }
            }
        }

        let published = tracker.published_requests(deployment_id);
        if let Some(kept) = without_requests(&instance.spec.webhook_requests, &published) {
            let reference = IdentityInstanceRef {
                name: name.to_string(),
                namespace: namespace.to_string(),
            };

            if let Err(err) = patch_requests(&self.client, &reference, instance, &kept).await {
                warn!(%err, %deployment_id, "failed to prune webhook requests");
            }
        }
    }

    async fn report_agents(
        &self,
        instance: &IdentityInstance,
        deployment_id: Uuid,
        tracker: &mut AgentsTracker,
    ) {
        let observation = AgentsObservation::of(instance.status.as_ref());

        if !tracker.is_due(deployment_id, &observation) {
            return;
        }
        let Some(report) = build_agents_report(deployment_id, &observation) else {
            return;
        };

        match self.webhook_outcomes.publish_agents(&report).await {
            Ok(()) => tracker.record(deployment_id, observation),
            Err(err) => {
                warn!(%err, %deployment_id, "failed to publish an agents outcome");
            }
        }
    }

    async fn report_smtp(
        &self,
        instance: &IdentityInstance,
        deployment_id: Uuid,
        tracker: &mut SmtpTracker,
    ) {
        let observation = SmtpObservation::of(instance.status.as_ref());

        tracker.retain_observed(deployment_id, &observation);

        let due: Vec<_> = tracker
            .due(deployment_id, &observation)
            .into_iter()
            .map(|status| (status, build_smtp_report(deployment_id, status)))
            .collect();

        let mut published = Vec::new();
        for (status, report) in &due {
            match self.webhook_outcomes.publish_smtp(report).await {
                Ok(()) => published.push(*status),
                Err(err) => {
                    warn!(%err, %deployment_id, realm = %status.realm, "failed to publish an smtp outcome");
                }
            }
        }

        for status in published {
            tracker.record(deployment_id, status);
        }
    }

    async fn read_upgrade(
        &self,
        instance: &IdentityInstance,
        deployment_id: Uuid,
    ) -> Option<InFlightUpgrade> {
        let namespace = instance.metadata.namespace.as_deref()?;
        let api: Api<IdentityInstanceUpgrade> = Api::namespaced(self.client.clone(), namespace);

        match api.get_opt(&format!("upgrade-{deployment_id}")).await {
            Ok(found) => found.as_ref().map(observed_upgrade),
            Err(err) => {
                warn!(%err, %deployment_id, "failed to read the upgrade; reporting without it");
                None
            }
        }
    }

    async fn read_secrets(&self, instance: &str, namespace: &str) -> BTreeMap<String, String> {
        let api: Api<Secret> = Api::namespaced(self.client.clone(), namespace);

        let secret = match api.get_opt(&secrets_secret_name(instance)).await {
            Ok(Some(secret)) => secret,
            Ok(None) => return BTreeMap::new(),
            Err(err) => {
                warn!(%err, instance, "failed to read the webhook secrets");
                return BTreeMap::new();
            }
        };

        secret
            .data
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(key, value)| String::from_utf8(value.0).ok().map(|text| (key, text)))
            .collect()
    }

    /// Runs until the watch stream ends, which it does not do on its own.
    pub async fn run(&self) -> Result<(), GenesisError> {
        let mut stream = Box::pin(instance_events(self.client.clone()));

        // What was last reported, and when. Suppresses the republishing of the
        // whole cluster on every resync, without suppressing it for ever.
        //
        // The expiry is the important half. A report can be lost after it is
        // published -- a broker restart, a consumer that cannot read it -- and
        // a watcher that fires once per transition would leave that deployment
        // wrong until something else happened to it. Re-reporting on a slow
        // clock makes the status converge instead: whatever went missing is
        // sent again, and the control plane ignores a report that changes
        // nothing.
        let mut reported = Reported::new();

        let mut webhooks = WebhookTracker::default();
        let mut agents = AgentsTracker::default();
        let mut smtp = SmtpTracker::default();
        let mut iam = IamTracker::default();

        info!("watching IdentityInstance status");

        while let Some(event) = stream.next().await {
            let instance = match event {
                Ok(Event::Apply(instance)) => instance,
                Ok(Event::InitApply(instance)) => instance,
                Ok(Event::Delete(instance)) => {
                    if let Some(id) = deployment_id_of(instance.metadata.name.as_deref()) {
                        forget_unsettled(&mut reported, id);
                        self.report_gone(id).await;
                    }
                    continue;
                }
                Ok(Event::Init) | Ok(Event::InitDone) => continue,
                Err(err) => {
                    // The watcher reconnects on its own; failing the loop here
                    // would take Genesis down over a dropped connection.
                    warn!(%err, "identity instance watch error");
                    continue;
                }
            };

            let Some(deployment_id) = deployment_id_of(instance.metadata.name.as_deref()) else {
                // Something else created an IdentityInstance in this cluster.
                // Not ours to report on.
                continue;
            };

            self.report_webhooks(&instance, deployment_id, &mut webhooks)
                .await;
            self.report_agents(&instance, deployment_id, &mut agents)
                .await;
            self.report_smtp(&instance, deployment_id, &mut smtp).await;
            self.report_iam(&instance, deployment_id, &mut iam).await;
            self.report_dump_restore(&instance, deployment_id).await;

            let Some(settled) = outcome_for(instance.status.as_ref()) else {
                forget_unsettled(&mut reported, deployment_id);
                continue;
            };

            let upgrade = if settled == "running" {
                self.read_upgrade(&instance, deployment_id).await
            } else {
                None
            };
            let Some(verdict) = verdict_for(instance.status.as_ref(), upgrade.as_ref()) else {
                forget_unsettled(&mut reported, deployment_id);
                continue;
            };
            let outcome = verdict.outcome;

            // Read from the spec rather than the status: the spec is what the
            // operator was told to run, and it patches it before the rollout
            // begins, so it moves at the same moment the upgrade does.
            let version = instance.spec.version.clone();

            let previous = reported
                .get(&deployment_id)
                .map(|(last, last_version, at)| (*last, last_version.as_deref(), at.elapsed()));

            if !should_report(previous, outcome, Some(version.as_str())) {
                continue;
            }

            let report = DeploymentOutcomeReport {
                deployment_id,
                outcome: outcome.to_string(),
                version: Some(version.clone()),
                duration_seconds: None,
                reason: verdict.reason,
                restore_id: None,
                upgrade_run_id: verdict.run_id,
            };

            match self.outcomes.publish(report).await {
                Ok(()) => {
                    reported.insert(deployment_id, (outcome, Some(version), Instant::now()));
                }
                Err(err) => {
                    // Left unrecorded on purpose, so the next event for this
                    // resource tries again. The watcher resyncs periodically,
                    // so "the next event" is a matter of minutes at worst.
                    warn!(%err, %deployment_id, "failed to publish an outcome");
                }
            }
        }

        Ok(())
    }
}

/// What was last published for each deployment: the outcome, the version, and when.
type Reported = HashMap<Uuid, (&'static str, Option<String>, Instant)>;

/// What was last published for a deployment, and how long ago.
type LastReport<'a> = (&'a str, Option<&'a str>, Duration);

/// Drops what was last published for a deployment that is not settled.
///
/// An instance that stops serving has left the state it was reported in, and
/// the control plane has moved on with it: a stop is answered at once, and a
/// start puts the deployment back to `in_progress` until the data plane says
/// it is serving. If the memory outlived the gap, the instance coming back
/// would look like an unchanged `running` and stay quiet for the whole window,
/// and a started deployment would read as starting until something else
/// happened to it.
fn forget_unsettled(reported: &mut Reported, deployment_id: Uuid) {
    reported.remove(&deployment_id);
}

/// Whether an observation is worth publishing, given what was last published
/// for this deployment and how long ago.
///
/// A change always is. An unchanged one is, once it has gone quiet for long
/// enough -- which is what turns this from a watcher that fires on transitions
/// into one that converges. Publishing a report is not delivering it, and
/// without the second clause a status lost downstream stays wrong until
/// something else happens to that deployment.
///
/// The version counts as part of the observation. An upgrade leaves the
/// outcome at `running` and moves only the version, so comparing outcomes
/// alone would hold the news that it landed for as long as the quiet window.
fn should_report(previous: Option<LastReport<'_>>, outcome: &str, version: Option<&str>) -> bool {
    match previous {
        None => true,
        Some((last, last_version, _)) if last != outcome || last_version != version => true,
        Some((_, _, since)) => since >= REPORT_AGAIN_AFTER,
    }
}

/// The outcome an operator-written status corresponds to, if any.
///
/// Every other phase is a deployment still on its way, and reporting one would
/// replace a truthful `in_progress` with a different kind of "not yet".
fn outcome_for(status: Option<&IdentityInstanceStatus>) -> Option<&'static str> {
    match status?.settled()? {
        Settled::Serving => Some("running"),
        Settled::Failed => Some("failed"),
    }
}

/// What a settled instance is reported as, once the upgrade resource beside it
/// has been read.
///
/// A rolled-back upgrade leaves the instance `Running` and ready on the
/// version it had before, which on its own is indistinguishable from an
/// upgrade that has not started. The operator records the difference on the
/// upgrade resource, and only there.
#[derive(Debug, PartialEq, Eq)]
struct Verdict {
    outcome: &'static str,
    reason: Option<String>,
    run_id: Option<Uuid>,
}

fn verdict_for(
    status: Option<&IdentityInstanceStatus>,
    upgrade: Option<&InFlightUpgrade>,
) -> Option<Verdict> {
    let outcome = outcome_for(status)?;

    match upgrade {
        Some(upgrade)
            if outcome == "running"
                && upgrade.conclusion == Some(UpgradeConclusion::RolledBack) =>
        {
            Some(Verdict {
                outcome: "rolled_back",
                reason: upgrade.reason.clone(),
                run_id: upgrade.run_id,
            })
        }
        _ => Some(Verdict {
            outcome,
            reason: status
                .filter(|_| outcome == "failed")
                .and_then(|status| status.start_failure())
                .map(ToString::to_string),
            run_id: None,
        }),
    }
}

/// Recovers the deployment id from the resource name.
///
/// Genesis names these `deployment-{uuid}` when it applies them, so the name is
/// the link back to the control plane's row. Anything not matching that shape
/// was created by something else and is not reported on.
fn deployment_id_of(name: Option<&str>) -> Option<Uuid> {
    name?
        .strip_prefix("deployment-")
        .and_then(|id| Uuid::parse_str(id).ok())
}

/// Waits longer and longer between two attempts while the API server does not
/// answer: the watcher itself would ask again at once.
///
/// It also announces each attempt with an `Init`, which would count as an
/// answer and start the wait over. Nothing here needs it.
fn instance_events(
    client: Client,
) -> impl Stream<Item = watcher::Result<Event<IdentityInstance>>> + Send {
    let api: Api<IdentityInstance> = Api::all(client);
    watcher::watcher(api, watcher::Config::default())
        .filter(|event| !matches!(event, Ok(Event::Init)))
        .default_backoff()
}

#[cfg(test)]
mod tests {
    use super::*;
    use autharie_crds::common::types::Phase;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[tokio::test(start_paused = true)]
    async fn an_api_server_that_is_down_is_asked_less_and_less_often() {
        const ENOUGH: u32 = 50;
        let asked = Arc::new(AtomicU32::new(0));
        let api_server = tower::service_fn({
            let asked = asked.clone();
            move |_: http::Request<kube::client::Body>| {
                let asked = asked.fetch_add(1, Ordering::SeqCst);
                async move {
                    if asked >= ENOUGH {
                        std::future::pending::<()>().await;
                    }
                    Err::<http::Response<kube::client::Body>, _>(std::io::Error::other("down"))
                }
            }
        });
        let mut events = Box::pin(instance_events(Client::new(api_server, "default")));

        let _ = tokio::time::timeout(Duration::from_secs(60), async {
            while events.next().await.is_some() {}
        })
        .await;

        let asked = asked.load(Ordering::SeqCst);
        assert!((3..20).contains(&asked), "asked {asked} times in a minute");
    }

    fn status(phase: Phase, ready: bool) -> IdentityInstanceStatus {
        IdentityInstanceStatus {
            phase: Some(phase),
            ready,
            ..Default::default()
        }
    }

    /// The stop and start of a deployment: the instance stops serving, the
    /// control plane records `stopped`, and on start it records `in_progress`
    /// and waits to be told. Serving again at the same version is, to a watcher
    /// that remembered, the `running` it already published.
    #[test]
    fn serving_again_after_a_gap_is_reported_at_once() {
        let id = Uuid::new_v4();
        let mut reported = Reported::new();
        reported.insert(id, ("running", Some("26.0.0".to_string()), Instant::now()));

        forget_unsettled(&mut reported, id);

        let previous = reported
            .get(&id)
            .map(|(last, version, at)| (*last, version.as_deref(), at.elapsed()));
        assert!(should_report(previous, "running", Some("26.0.0")));
    }

    #[test]
    fn what_is_still_serving_stays_quiet() {
        let id = Uuid::new_v4();
        let mut reported = Reported::new();
        reported.insert(id, ("running", Some("26.0.0".to_string()), Instant::now()));

        let previous = reported
            .get(&id)
            .map(|(last, version, at)| (*last, version.as_deref(), at.elapsed()));
        assert!(!should_report(previous, "running", Some("26.0.0")));
    }

    #[test]
    fn forgetting_one_deployment_leaves_the_others_remembered() {
        let (stopped, running) = (Uuid::new_v4(), Uuid::new_v4());
        let mut reported = Reported::new();
        reported.insert(stopped, ("running", None, Instant::now()));
        reported.insert(running, ("running", None, Instant::now()));

        forget_unsettled(&mut reported, stopped);

        assert!(!reported.contains_key(&stopped));
        assert!(reported.contains_key(&running));
    }

    #[test]
    fn a_deployment_never_reported_on_is_reported() {
        assert!(should_report(None, "running", Some("26.0.0")));
    }

    #[test]
    fn a_changed_outcome_is_reported_immediately() {
        assert!(should_report(
            Some(("running", Some("26.0.0"), Duration::from_secs(1))),
            "failed",
            Some("26.0.0")
        ));
    }

    /// The resync redelivers every resource. Without this, a data plane with a
    /// hundred deployments would republish all hundred every time the watch
    /// reconnects.
    #[test]
    fn an_unchanged_outcome_stays_quiet_for_a_while() {
        assert!(!should_report(
            Some(("running", Some("26.0.0"), Duration::from_secs(1))),
            "running",
            Some("26.0.0")
        ));
    }

    /// The half that makes this converge, and the one this project needed: a
    /// report was published, lost downstream, and the deployment stayed wrong.
    /// Re-reporting on a slow clock repairs that without anyone noticing.
    #[test]
    fn an_unchanged_outcome_is_reported_again_once_it_has_gone_stale() {
        assert!(should_report(
            Some(("running", Some("26.0.0"), REPORT_AGAIN_AFTER)),
            "running",
            Some("26.0.0")
        ));
    }

    /// An upgrade never changes the outcome: the instance was running before
    /// and is running after. Only the version moves, so comparing outcomes
    /// alone would sit on the news for as long as the quiet window.
    #[test]
    fn a_version_that_moved_is_reported_immediately() {
        assert!(should_report(
            Some(("running", Some("26.0.0"), Duration::from_secs(1))),
            "running",
            Some("26.0.1")
        ));
    }

    #[test]
    fn a_running_and_ready_instance_is_reported_as_running() {
        assert_eq!(
            outcome_for(Some(&status(Phase::Running, true))),
            Some("running")
        );
    }

    /// `Running` says the resources exist; `ready` says traffic reaches them.
    /// Reporting on the phase alone would mark a deployment live while its
    /// ingress is still coming up.
    #[test]
    fn running_without_ready_is_not_reported() {
        assert_eq!(outcome_for(Some(&status(Phase::Running, false))), None);
    }

    /// The operator saying it gave up is an observation, not a timeout, which
    /// is why reporting failure needs no policy about when to declare one.
    #[test]
    fn a_failed_instance_is_reported_however_ready_reads() {
        assert_eq!(
            outcome_for(Some(&status(Phase::Failed, false))),
            Some("failed")
        );
    }

    #[test]
    fn an_instance_that_never_started_is_reported_failed_with_its_reason() {
        use autharie_crds::common::types::{Condition, ConditionStatus};

        let status = IdentityInstanceStatus {
            conditions: vec![Condition {
                condition_type: "Started".to_string(),
                status: ConditionStatus::False,
                last_transition_time: "2026-12-22T09:00:00Z".to_string(),
                reason: Some("NeverStarted".to_string()),
                message: Some("its database was not ready within 30 minutes".to_string()),
            }],
            ..status(Phase::Failed, false)
        };

        assert_eq!(
            verdict_for(Some(&status), None),
            Some(Verdict {
                outcome: "failed",
                reason: Some("its database was not ready within 30 minutes".to_string()),
                run_id: None,
            })
        );
    }

    /// Every intermediate phase is a deployment still on its way. Reporting one
    /// would replace a truthful `in_progress` with a different kind of "not
    /// yet".
    #[test]
    fn phases_on_the_way_are_not_reported() {
        for phase in [
            Phase::Pending,
            Phase::DatabaseProvisioning,
            Phase::Deploying,
            Phase::Updating,
            Phase::Upgrading,
            Phase::Stopped,
            Phase::Deleting,
        ] {
            assert_eq!(
                outcome_for(Some(&status(phase.clone(), true))),
                None,
                "{phase:?}"
            );
        }
    }

    #[test]
    fn an_instance_with_no_status_yet_is_not_reported() {
        assert_eq!(outcome_for(None), None);
    }

    fn upgrade(conclusion: Option<UpgradeConclusion>) -> InFlightUpgrade {
        InFlightUpgrade {
            target_version: "26.0.1".to_string(),
            conclusion,
            reason: Some("the message".to_string()),
            run_id: Some(Uuid::from_u128(3)),
        }
    }

    #[test]
    fn a_rolled_back_upgrade_on_a_serving_instance_is_reported_as_rolled_back() {
        let status = status(Phase::Running, true);
        let rolled_back = InFlightUpgrade {
            reason: Some("image pull failed".to_string()),
            ..upgrade(Some(UpgradeConclusion::RolledBack))
        };

        assert_eq!(
            verdict_for(Some(&status), Some(&rolled_back)),
            Some(Verdict {
                outcome: "rolled_back",
                reason: Some("image pull failed".to_string()),
                run_id: Some(Uuid::from_u128(3)),
            })
        );
    }

    #[test]
    fn a_rolled_back_upgrade_without_a_run_id_reports_none() {
        let status = status(Phase::Running, true);
        let rolled_back = InFlightUpgrade {
            run_id: None,
            ..upgrade(Some(UpgradeConclusion::RolledBack))
        };

        let verdict = verdict_for(Some(&status), Some(&rolled_back)).expect("settled");

        assert_eq!(verdict.outcome, "rolled_back");
        assert_eq!(verdict.run_id, None);
    }

    #[test]
    fn without_a_rolled_back_upgrade_a_serving_instance_is_just_running() {
        let status = status(Phase::Running, true);
        let plain = Verdict {
            outcome: "running",
            reason: None,
            run_id: None,
        };

        assert_eq!(verdict_for(Some(&status), None), Some(plain));
        for conclusion in [None, Some(UpgradeConclusion::Failed)] {
            assert_eq!(
                verdict_for(Some(&status), Some(&upgrade(conclusion))),
                Some(Verdict {
                    outcome: "running",
                    reason: None,
                    run_id: None,
                })
            );
        }
    }

    #[test]
    fn a_failed_instance_stays_failed_whatever_the_upgrade_says() {
        let status = status(Phase::Failed, false);

        assert_eq!(
            verdict_for(
                Some(&status),
                Some(&upgrade(Some(UpgradeConclusion::RolledBack)))
            ),
            Some(Verdict {
                outcome: "failed",
                reason: None,
                run_id: None,
            })
        );
    }

    #[test]
    fn an_unsettled_instance_has_no_verdict() {
        let status = status(Phase::Upgrading, true);

        assert_eq!(
            verdict_for(
                Some(&status),
                Some(&upgrade(Some(UpgradeConclusion::RolledBack)))
            ),
            None
        );
    }

    #[test]
    fn running_to_rolled_back_is_a_change_worth_reporting() {
        assert!(should_report(
            Some(("running", Some("26.0.0"), Duration::from_secs(1))),
            "rolled_back",
            Some("26.0.0")
        ));
    }

    #[test]
    fn the_deployment_id_is_recovered_from_the_name() {
        let id = uuid::Uuid::new_v4();

        assert_eq!(
            deployment_id_of(Some(&format!("deployment-{id}"))),
            Some(id)
        );
    }

    /// A cluster can hold `IdentityInstance` resources nobody here created --
    /// the local tooling installs one as an example. Reporting on those would
    /// send the control plane an id it has never seen.
    #[test]
    fn an_instance_this_data_plane_did_not_create_is_ignored() {
        assert_eq!(deployment_id_of(Some("cloud-iam-ferriskey")), None);
        assert_eq!(deployment_id_of(Some("deployment-not-a-uuid")), None);
        assert_eq!(deployment_id_of(None), None);
    }
}
