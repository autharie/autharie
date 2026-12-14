use autharie_core::deployments::Deployment;
use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{errors::ApiError, state::AppState};

#[derive(Serialize, ToSchema, PartialEq)]
pub struct DeploymentView {
    #[serde(flatten)]
    pub deployment: Deployment,
    /// The public hostname, from the same function DNS and the reachability
    /// probe use. `null` when this installation has no DNS zone configured.
    pub hostname: Option<String>,
    /// When the deployment stopped answering: the time of the first failed
    /// check of the run it is in, in UTC. `null` when it answers, when it is
    /// not expected to (it is not running), when it has no check yet, or when
    /// its latest check is more than five minutes old.
    pub unreachable_since: Option<DateTime<Utc>>,
}

// Added here rather than on the domain entity: the hostname depends on the
// installation's zone, which the entity does not know.
impl DeploymentView {
    pub fn new(
        deployment: Deployment,
        zone: Option<&str>,
        unreachable_since: Option<DateTime<Utc>>,
    ) -> Self {
        let hostname = zone.map(|zone| autharie_core::dns::hostname_for(&deployment.name.0, zone));

        Self {
            deployment,
            hostname,
            unreachable_since,
        }
    }
}

pub async fn view_of(state: &AppState, deployment: Deployment) -> Result<DeploymentView, ApiError> {
    let unreachable_since = state
        .service
        .unreachable_since(std::slice::from_ref(&deployment))
        .await?
        .get(&deployment.id)
        .copied();

    Ok(DeploymentView::new(
        deployment,
        state.args.ovh.domain().as_deref(),
        unreachable_since,
    ))
}

#[cfg(test)]
mod tests {
    use autharie_core::{
        dataplane::value_objects::{DataPlaneId, DeploymentResources},
        deployments::{DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus},
        organisation::OrganisationId,
        user::UserId,
        version::Version,
    };
    use uuid::Uuid;

    use super::*;

    fn deployment() -> Deployment {
        let at = DateTime::from_timestamp(1_700_000_000, 0).expect("valid timestamp");

        Deployment {
            topology: Default::default(),
            id: DeploymentId(Uuid::nil()),
            organisation_id: OrganisationId(Uuid::nil()),
            dataplane_id: DataPlaneId(Uuid::nil()),
            name: DeploymentName("view".to_string()),
            kind: DeploymentKind::Ferriskey,
            version: Version::new(26, 0, 1),
            status: DeploymentStatus::Successful,
            namespace: "view".to_string(),
            environment: autharie_core::deployments::environment::Environment::Development,
            offer: None,
            restored_from: None,
            resources: DeploymentResources::DEFAULT,
            created_by: UserId(Uuid::nil()),
            created_at: at,
            updated_at: at,
            deployed_at: None,
            deleted_at: None,
            auto_upgrade: Default::default(),
            maintenance_window: None,
            network_access: autharie_core::deployments::network::NetworkAccess::Open,
            last_verified_restore_at: None,
            last_restore_drill_seconds: None,
            log_shipping_enabled: false,
            failure_reason: None,
            iam_settings: Default::default(),
            distribution: Default::default(),
        }
    }

    #[test]
    fn unreachable_since_is_null_when_there_is_none() {
        let json = serde_json::to_value(DeploymentView::new(deployment(), None, None))
            .expect("serialises");

        assert_eq!(json["unreachable_since"], serde_json::Value::Null);
        assert!(
            json.as_object()
                .expect("an object")
                .contains_key("unreachable_since")
        );
    }

    #[test]
    fn unreachable_since_is_an_rfc_3339_time_when_set() {
        let since = DateTime::from_timestamp(1_700_000_120, 0).expect("valid timestamp");
        let json = serde_json::to_value(DeploymentView::new(deployment(), None, Some(since)))
            .expect("serialises");

        assert_eq!(json["unreachable_since"], "2023-11-14T22:15:20Z");
    }
}
