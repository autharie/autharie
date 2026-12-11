use autharie_auth::Identity;
use autharie_core::{
    backups::dumps::{Dump, DumpName, DumpRestore},
    deployments::DeploymentId,
    organisation::OrganisationId,
};
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments/{deployment_id}/dumps")]
pub struct DumpsRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments/{deployment_id}/dumps/{dump}/restore")]
pub struct RestoreDumpRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
    pub dump: String,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ListDumpsResponse {
    /// Newest first.
    pub data: Vec<Dump>,

    /// The most recent restore of this deployment, if there ever was one.
    pub restore: Option<DumpRestore>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct DumpRestoreResponse {
    pub data: DumpRestore,
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/deployments/{deployment_id}/dumps",
    summary = "list the nightly dumps of a free deployment",
    tag = "deployments",
    description = "Empty for a deployment that is not on the shared database and for an \
                   installation with no archive bucket. The most recent restore is returned \
                   beside the list, whatever became of it.",
    params(DumpsRoute),
    responses(
        (status = 200, description = "The dumps, newest first", body = ListDumpsResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this organisation's backups", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_dumps_handler(
    DumpsRoute {
        organisation_id,
        deployment_id,
    }: DumpsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ListDumpsResponse>, ApiError> {
    let (data, restore) = state
        .service
        .list_dumps(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            state.dump_store.as_ref(),
        )
        .await?;

    Ok(Response::OK(ListDumpsResponse { data, restore }))
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/deployments/{deployment_id}/dumps/{dump}/restore",
    summary = "put a nightly dump back in place",
    tag = "deployments",
    description = "Replaces the deployment's data with the dump. Answers when the data plane \
                   has been told, not when the restore is done: the outcome appears as the \
                   restore of the dumps list once the data plane reports it.",
    params(RestoreDumpRoute),
    responses(
        (status = 202, description = "The data plane has been told to restore it", body = DumpRestoreResponse),
        (status = 400, description = "Not the name of a dump", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not restore this deployment", body = ApiError),
        (status = 404, description = "No such deployment, or no such dump", body = ApiError),
        (status = 409, description = "Not on the shared database, not running, a restore already in flight, or no archive bucket", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn restore_dump_handler(
    RestoreDumpRoute {
        organisation_id,
        deployment_id,
        dump,
    }: RestoreDumpRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<DumpRestoreResponse>, ApiError> {
    crate::acting::acting_user(&identity)?;

    let dump = DumpName::new(&dump)?;

    let restore = state
        .service
        .restore_dump(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            dump,
            state.dump_store.as_ref(),
        )
        .await?;

    Ok(Response::Accepted(DumpRestoreResponse { data: restore }))
}
