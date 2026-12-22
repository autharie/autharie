use std::collections::BTreeMap;
use std::time::Duration;

use autharie_crds::v1alpha::identity_instance::IdentityInstance;
use chrono::{DateTime, TimeDelta, Utc};
use k8s_openapi::api::core::v1::Namespace;
use kube::api::{DeleteParams, ListParams, Patch, PatchParams};
use kube::core::ObjectMeta;
use kube::{Api, Client};
use tokio::time::{MissedTickBehavior, interval};
use tracing::{info, warn};

use crate::domain::error::GenesisError;
use crate::infrastructure::kubernetes::identity_instance::{
    FIELD_MANAGER, MANAGED_BY_LABEL, created_by_genesis, is_not_found,
};

/// When the deployment of a namespace was last known to be going, in Unix
/// seconds.
///
/// Creating a deployment applies the namespace's labels again without this
/// one, which takes it off.
const VACATED_LABEL: &str = "autharie.fr/vacated-at";

/// How long a namespace outlives its deployment.
///
/// CloudNativePG gives a database up to half an hour to stop and to ship its
/// last WAL, with credentials it reads from this namespace, and Herald reports
/// the last archives from the resources in it. Removing the namespace earlier
/// would cost the end of the archive a deleted deployment is restored from.
const GRACE: TimeDelta = TimeDelta::hours(1);

const EVERY: Duration = Duration::from_secs(600);

/// Marks the namespace of a deployment that is being deleted, so that it is
/// removed after the grace even if Genesis restarts in between.
pub(super) async fn mark(
    client: &Client,
    namespace: &str,
    now: DateTime<Utc>,
) -> Result<(), GenesisError> {
    let api: Api<Namespace> = Api::all(client.clone());
    let existing = api.get_opt(namespace).await.map_err(kubernetes)?;

    let Some(existing) = existing.filter(created_by_genesis) else {
        return Ok(());
    };
    if vacated_at(&existing).is_some() {
        return Ok(());
    }

    stamp(&api, namespace, now).await
}

async fn stamp(
    api: &Api<Namespace>,
    namespace: &str,
    now: DateTime<Utc>,
) -> Result<(), GenesisError> {
    api.patch(
        namespace,
        &PatchParams::apply(FIELD_MANAGER).force(),
        &Patch::Apply(&marked(namespace, now)),
    )
    .await
    .map(drop)
    .map_err(kubernetes)
}

fn marked(namespace: &str, now: DateTime<Utc>) -> Namespace {
    Namespace {
        metadata: ObjectMeta {
            name: Some(namespace.to_string()),
            labels: Some(BTreeMap::from([
                (MANAGED_BY_LABEL.to_string(), FIELD_MANAGER.to_string()),
                (VACATED_LABEL.to_string(), now.timestamp().to_string()),
            ])),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn vacated_at(namespace: &Namespace) -> Option<DateTime<Utc>> {
    let labels = namespace.metadata.labels.as_ref()?;
    let seconds = labels.get(VACATED_LABEL)?.parse().ok()?;
    DateTime::from_timestamp(seconds, 0)
}

fn is_due(namespace: &Namespace, now: DateTime<Utc>) -> bool {
    created_by_genesis(namespace)
        && namespace.metadata.deletion_timestamp.is_none()
        && vacated_at(namespace).is_some_and(|at| now - at >= GRACE)
}

fn kubernetes(error: kube::Error) -> GenesisError {
    GenesisError::Kubernetes {
        message: error.to_string(),
    }
}

/// Removes the namespaces whose deployment has been gone for a while.
pub struct VacatedNamespaces {
    client: Client,
}

impl VacatedNamespaces {
    pub fn new(client: Client) -> Self {
        Self { client }
    }

    pub async fn run(&self) {
        let mut ticker = interval(EVERY);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if let Err(error) = self.sweep(Utc::now()).await {
                warn!(%error, "could not look for the namespaces of deleted deployments");
            }
        }
    }

    async fn sweep(&self, now: DateTime<Utc>) -> Result<(), GenesisError> {
        let api: Api<Namespace> = Api::all(self.client.clone());
        let marked = api
            .list(&ListParams::default().labels(VACATED_LABEL))
            .await
            .map_err(kubernetes)?;

        for namespace in marked.items.iter().filter(|item| is_due(item, now)) {
            let Some(name) = namespace.metadata.name.as_deref() else {
                continue;
            };
            if let Err(error) = self.remove(&api, name, now).await {
                warn!(namespace = %name, %error, "a deleted deployment's namespace is still there");
            }
        }

        Ok(())
    }

    async fn remove(
        &self,
        api: &Api<Namespace>,
        name: &str,
        now: DateTime<Utc>,
    ) -> Result<(), GenesisError> {
        let instances: Api<IdentityInstance> = Api::namespaced(self.client.clone(), name);
        let held = instances
            .list_metadata(&ListParams::default().limit(1))
            .await
            .map_err(kubernetes)?;
        if !held.items.is_empty() {
            // The grace is for what follows the instance, so it starts over
            // for as long as the instance is still going.
            return stamp(api, name, now).await;
        }

        info!(namespace = %name, "removing the namespace of a deleted deployment");
        match api.delete(name, &DeleteParams::default()).await {
            Err(error) if !is_not_found(&error) => Err(kubernetes(error)),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;
    use kube::client::Body;
    use serde_json::{Value, json};

    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_766_400_000, 0).unwrap()
    }

    fn vacated(ago: TimeDelta) -> Namespace {
        marked("acme-prod", now() - ago)
    }

    #[test]
    fn a_namespace_is_due_once_the_grace_has_passed() {
        assert!(is_due(&vacated(TimeDelta::minutes(60)), now()));
        assert!(!is_due(&vacated(TimeDelta::minutes(59)), now()));
    }

    #[test]
    fn a_namespace_that_is_not_genesis_own_or_not_vacated_is_never_due() {
        let mut foreign = vacated(TimeDelta::days(1));
        foreign
            .metadata
            .labels
            .as_mut()
            .unwrap()
            .remove(MANAGED_BY_LABEL);
        let mut lived_in = vacated(TimeDelta::days(1));
        lived_in
            .metadata
            .labels
            .as_mut()
            .unwrap()
            .remove(VACATED_LABEL);
        let mut going = vacated(TimeDelta::days(1));
        going.metadata.deletion_timestamp = Some(Time(now()));

        for namespace in [foreign, lived_in, going] {
            assert!(!is_due(&namespace, now()));
        }
    }

    /// An API server holding `namespaces`, with an instance in each namespace
    /// of `lived_in`. Answers with what was asked to be written.
    fn api_server(
        namespaces: Vec<Namespace>,
        lived_in: &'static [&'static str],
    ) -> (Client, Arc<Mutex<Vec<String>>>) {
        let writes = Arc::new(Mutex::new(Vec::new()));
        let seen = writes.clone();
        let service = tower::service_fn(move |request: http::Request<Body>| {
            let path = request.uri().path().to_string();
            let answer = if path.ends_with("/identityinstances") {
                let held = lived_in
                    .iter()
                    .any(|name| path.contains(&format!("/{name}/")));
                let items: Vec<Value> = held
                    .then(|| json!({ "metadata": { "name": "deployment-1" } }))
                    .into_iter()
                    .collect();
                (200, json!({ "metadata": {}, "items": items }))
            } else if request.method() != http::Method::GET {
                seen.lock()
                    .unwrap()
                    .push(format!("{} {path}", request.method()));
                (200, json!({ "metadata": { "name": "acme-prod" } }))
            } else if path == "/api/v1/namespaces" {
                (200, json!({ "metadata": {}, "items": namespaces }))
            } else {
                let name = path.rsplit('/').next().unwrap_or_default();
                match namespaces
                    .iter()
                    .find(|item| item.metadata.name.as_deref() == Some(name))
                {
                    Some(found) => (200, json!(found)),
                    None => (
                        404,
                        json!({
                            "status": "Failure", "reason": "NotFound", "message": "", "code": 404,
                        }),
                    ),
                }
            };
            async move {
                let (status, body) = answer;
                http::Response::builder()
                    .status(status)
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
            }
        });
        (Client::new(service, "default"), writes)
    }

    fn named(name: &str, ago: TimeDelta) -> Namespace {
        marked(name, now() - ago)
    }

    #[tokio::test]
    async fn a_namespace_past_the_grace_is_removed_or_given_more_time_if_lived_in() {
        let (client, writes) = api_server(
            vec![
                named("empty", TimeDelta::hours(2)),
                named("lived-in", TimeDelta::hours(2)),
                named("recent", TimeDelta::minutes(5)),
            ],
            &["lived-in"],
        );

        VacatedNamespaces::new(client)
            .sweep(now())
            .await
            .expect("the sweep runs");

        assert_eq!(
            *writes.lock().unwrap(),
            [
                "DELETE /api/v1/namespaces/empty",
                "PATCH /api/v1/namespaces/lived-in",
            ]
        );
    }

    #[tokio::test]
    async fn a_deletion_marks_its_namespace_once_and_no_other_owner_s() {
        let mut fresh = named("fresh", TimeDelta::zero());
        fresh
            .metadata
            .labels
            .as_mut()
            .unwrap()
            .remove(VACATED_LABEL);
        let mut foreign = fresh.clone();
        foreign.metadata.name = Some("foreign".to_string());
        foreign.metadata.labels = None;
        let (client, writes) = api_server(
            vec![fresh, foreign, named("marked", TimeDelta::minutes(5))],
            &[],
        );

        for name in ["fresh", "foreign", "marked", "absent"] {
            mark(&client, name, now()).await.expect("the mark runs");
        }

        assert_eq!(*writes.lock().unwrap(), ["PATCH /api/v1/namespaces/fresh"]);
    }
}
