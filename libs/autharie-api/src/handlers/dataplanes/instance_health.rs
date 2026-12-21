use autharie_auth::Identity;
use autharie_core::{
    dataplane::value_objects::DataPlaneId,
    deployments::instance_health::{InstanceHealthReport, WalArchivingSignal},
};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tracing::error;
use utoipa::{IntoParams, ToSchema};

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/dataplanes/{dataplane_id}/instance-health")]
pub struct InstanceHealthRoute {
    pub dataplane_id: DataPlaneId,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct InstanceHealthRequest {
    pub checks: Vec<InstanceHealthReport>,
}

#[derive(Serialize, ToSchema, PartialEq, Debug)]
pub struct InstanceHealthResponseData {
    /// Entries stored. An entry for a deployment that is not on this data
    /// plane is skipped, so this can be lower than the number sent.
    pub recorded: u64,
}

#[derive(Serialize, ToSchema, PartialEq, Debug)]
pub struct InstanceHealthResponse {
    data: InstanceHealthResponseData,
}

#[utoipa::path(
    post,
    path = "/{dataplane_id}/instance-health",
    summary = "report whether each deployment's instance is ready",
    tag = "dataplanes",
    description = "Records, for each deployment on this data plane, whether its instance \
                   answered its readiness check from inside the cluster. The control plane \
                   reads these for deployments whose public address it is not allowed to \
                   reach. Entries for deployments that are not on this data plane are skipped. \
                   An entry carrying `wal_archiving` opens a `deployment.archiving_failing` \
                   signal on the deployment while it is `failing`, and closes it once it is \
                   `healthy`; an entry without it leaves the signal as it is.",
    params(InstanceHealthRoute),
    request_body = InstanceHealthRequest,
    responses(
        (status = 200, description = "Instance health recorded", body = InstanceHealthResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "Caller is not herald of this data plane", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(
        ("bearer_auth" = [])
    )
)]
pub async fn instance_health_handler(
    InstanceHealthRoute { dataplane_id }: InstanceHealthRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<InstanceHealthRequest>,
) -> Result<Response<InstanceHealthResponse>, ApiError> {
    let recorded = state
        .service
        .record_instance_health(identity, dataplane_id, &request.checks)
        .await?;

    settle_wal_archiving(&state, recorded.wal_archiving).await;

    Ok(Response::OK(InstanceHealthResponse {
        data: InstanceHealthResponseData {
            recorded: recorded.recorded,
        },
    }))
}

/// Best effort, like every other probe writing signals: the health is
/// recorded either way, and the next report, a minute later, tries again.
async fn settle_wal_archiving(state: &AppState, signals: Vec<WalArchivingSignal>) {
    for signal in signals {
        let written = match signal {
            WalArchivingSignal::Open(signal) => state.service.write_signal(signal).await,
            WalArchivingSignal::Close { dedup_key } => {
                state.service.close_signal(&dedup_key, Utc::now()).await
            }
        };
        if let Err(err) = written {
            error!(%err, "failed to settle a WAL archiving signal");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::app_state;
    use autharie_auth::Client;
    use uuid::Uuid;

    fn non_herald_identity() -> Identity {
        Identity::Client(Client {
            id: "id".to_string(),
            client_id: "some-other-service".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    #[tokio::test]
    async fn instance_health_requires_a_herald_identity() {
        let result = instance_health_handler(
            InstanceHealthRoute {
                dataplane_id: DataPlaneId(Uuid::new_v4()),
            },
            State(app_state()),
            Extension(non_herald_identity()),
            Json(InstanceHealthRequest { checks: vec![] }),
        )
        .await;

        assert!(result.is_err());
    }

    #[test]
    fn the_wire_body_is_a_list_of_deployment_ids_and_readiness() {
        let request: InstanceHealthRequest = serde_json::from_str(
            r#"{"checks":[{"deployment_id":"00000000-0000-0000-0000-000000000001","ready":true}]}"#,
        )
        .unwrap();

        assert_eq!(request.checks.len(), 1);
        assert!(request.checks[0].ready);
    }

    #[test]
    fn the_wire_answer_is_the_recorded_count_under_data() {
        let answer = InstanceHealthResponse {
            data: InstanceHealthResponseData { recorded: 2 },
        };

        assert_eq!(
            serde_json::to_string(&answer).unwrap(),
            r#"{"data":{"recorded":2}}"#
        );
    }
}
