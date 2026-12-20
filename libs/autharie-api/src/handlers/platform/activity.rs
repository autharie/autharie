use autharie_auth::Identity;
use autharie_core::{
    CoreError,
    activity::{Activity, ActivityWindow, ports::ActivityService},
};
use axum::{
    Extension,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath)]
#[typed_path("/platform/activity")]
pub struct ActivityRoute;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ActivityQuery {
    /// Start of the range, inclusive, RFC 3339.
    from: DateTime<Utc>,
    /// End of the range, exclusive, RFC 3339.
    to: DateTime<Utc>,
    /// Bucket length in seconds: 3600, 14400 or 86400.
    #[param(example = 86400)]
    bucket: i64,
}

impl ActivityQuery {
    fn window(&self) -> Result<ActivityWindow, CoreError> {
        Ok(ActivityWindow::try_new(self.from, self.to, self.bucket)?)
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ActivityResponse {
    pub data: Activity,
}

#[utoipa::path(
    get,
    path = "/activity",
    summary = "read the platform activity series",
    tag = "platform",
    description = "Sign-ins, active users, requests, deployments created, support tickets, \
                   failed provisions and staff actions over [from, to), one zero-filled point \
                   per bucket, each with its total and the total of the period of the same \
                   length just before from, and the median time deployments took to first run. \
                   The range is at most 366 days and at most 400 buckets. Active users is the \
                   latest count each deployment reported inside the bucket, summed over \
                   deployments, not a sum over minutes. Requires view_estate.",
    params(ActivityQuery),
    responses(
        (status = 200, description = "The series", body = ActivityResponse),
        (status = 400, description = "The range or the bucket is not accepted", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn platform_activity_handler(
    _: ActivityRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Query(query): Query<ActivityQuery>,
) -> Result<Response<ActivityResponse>, ApiError> {
    let window = query.window()?;

    let activity = state.service.platform_activity(identity, window).await?;

    Ok(Response::OK(ActivityResponse { data: activity }))
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse;
    use chrono::Duration;

    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    async fn call(range_hours: i64, bucket: i64) -> Result<Response<ActivityResponse>, ApiError> {
        let to = Utc::now();
        platform_activity_handler(
            ActivityRoute,
            State(app_state()),
            Extension(user_identity("operator-1")),
            Query(ActivityQuery {
                from: to - Duration::hours(range_hours),
                to,
                bucket,
            }),
        )
        .await
    }

    #[tokio::test]
    async fn spec_platform_activity_12_a_refused_window_is_a_bad_request() {
        for (hours, bucket) in [(24, 60), (0, 3600), (24 * 400, 86400), (24 * 30, 3600)] {
            let refused = call(hours, bucket).await.err().expect("a refusal");

            assert_eq!(
                refused.into_response().status(),
                axum::http::StatusCode::BAD_REQUEST,
                "{hours} {bucket}"
            );
        }
    }

    #[tokio::test]
    async fn spec_platform_activity_12_an_accepted_window_reaches_the_service() {
        assert!(matches!(
            call(24, 3600).await,
            Err(ApiError::InternalServerError { .. })
        ));
    }

    #[test]
    fn spec_platform_activity_12_a_missing_right_is_a_403() {
        let refused = ApiError::from(CoreError::MissingPlatformRight {
            right: "view_estate".to_string(),
        });

        assert_eq!(
            refused.into_response().status(),
            axum::http::StatusCode::FORBIDDEN
        );
    }
}
