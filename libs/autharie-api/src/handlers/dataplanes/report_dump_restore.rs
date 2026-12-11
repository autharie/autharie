use autharie_auth::Identity;
use autharie_core::{dataplane::value_objects::DataPlaneId, deployments::DeploymentId};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/dataplanes/{dataplane_id}/deployments/{deployment_id}/dump-restore")]
pub struct ReportDumpRestoreRoute {
    pub dataplane_id: DataPlaneId,
    pub deployment_id: DeploymentId,
}

#[derive(Deserialize, ToSchema)]
pub struct ReportDumpRestoreRequest {
    /// `dump_restore_succeeded` or `dump_restore_failed`.
    pub outcome: String,

    /// Why a restore failed.
    #[serde(default)]
    pub reason: Option<String>,

    /// The restore this report answers, as the control plane named it when it asked.
    pub restore_id: Uuid,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ReportDumpRestoreResponseData {}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ReportDumpRestoreResponse {
    data: ReportDumpRestoreResponseData,
}

fn succeeded(outcome: &str) -> Result<bool, ApiError> {
    match outcome {
        "dump_restore_succeeded" => Ok(true),
        "dump_restore_failed" => Ok(false),
        other => Err(ApiError::BadRequest {
            reason: format!("'{other}' is not an outcome a dump restore can report"),
        }),
    }
}

#[utoipa::path(
    post,
    path = "/{dataplane_id}/deployments/{deployment_id}/dump-restore",
    summary = "report how a dump restore ended",
    tag = "dataplanes",
    description = "Settles the named restore if it is still in flight. Reporting again, or \
                   reporting a restore that is already settled or unknown, is a success \
                   that changes nothing.",
    params(ReportDumpRestoreRoute),
    request_body = ReportDumpRestoreRequest,
    responses(
        (status = 200, description = "Outcome recorded", body = ReportDumpRestoreResponse),
        (status = 400, description = "Unknown outcome", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "Caller is not herald, or speaks for another data plane", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn report_dump_restore_handler(
    ReportDumpRestoreRoute {
        dataplane_id,
        deployment_id,
    }: ReportDumpRestoreRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<ReportDumpRestoreRequest>,
) -> Result<Response<ReportDumpRestoreResponse>, ApiError> {
    let succeeded = succeeded(&request.outcome)?;

    state
        .service
        .record_dump_restore_outcome(
            identity,
            dataplane_id,
            deployment_id,
            request.restore_id,
            succeeded,
            request.reason,
        )
        .await?;

    Ok(Response::OK(ReportDumpRestoreResponse {
        data: ReportDumpRestoreResponseData {},
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_outcomes_the_data_plane_can_report_are_accepted() {
        assert!(matches!(succeeded("dump_restore_succeeded"), Ok(true)));
        assert!(matches!(succeeded("dump_restore_failed"), Ok(false)));
    }

    #[test]
    fn an_unknown_outcome_is_a_bad_request() {
        assert!(matches!(
            succeeded("drill_succeeded"),
            Err(ApiError::BadRequest { .. })
        ));
    }
}
