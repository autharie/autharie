use autharie_auth::Identity;
use autharie_core::oncall::links::{ChatSystem, ChatUserId, LinkCode};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use url::Url;
use utoipa::{IntoParams, ToSchema};

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(Deserialize, ToSchema)]
pub struct StartOncallLinkRequest {
    /// The Discord user id, a snowflake.
    chat_user_id: String,
}

#[derive(Serialize, ToSchema, PartialEq, Debug)]
pub struct OncallLinkResponse {
    /// Where the operator confirms the link, signed in. Valid once.
    url: String,
    expires_at: DateTime<Utc>,
}

#[derive(TypedPath)]
#[typed_path("/platform/oncall/links")]
pub struct OncallLinksRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/oncall/links/{code}/confirm")]
pub struct OncallLinkConfirmRoute {
    pub code: String,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/oncall/links/discord/{chat_user_id}")]
pub struct OncallDiscordLinkRoute {
    pub chat_user_id: String,
}

fn link_url(base: &str, code: &LinkCode) -> Result<String, ApiError> {
    let mut url = Url::parse(base).map_err(|_| ApiError::ServiceUnavailable {
        reason: "ONCALL_LINK_URL is not a valid URL".to_string(),
    })?;
    url.query_pairs_mut().append_pair("code", code.expose());
    Ok(url.into())
}

fn configured_base(state: &AppState) -> Result<&str, ApiError> {
    state
        .args
        .oncall
        .link_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| ApiError::ServiceUnavailable {
            reason: "linking a chat account is not configured: ONCALL_LINK_URL is not set"
                .to_string(),
        })
}

#[utoipa::path(
    post,
    path = "/oncall/links",
    summary = "start linking a chat user to an operator",
    tag = "platform",
    description = "Only the on-call bot calls this. The answer carries a single-use link, valid \
                   for ten minutes, that an operator opens signed in to confirm.",
    request_body = StartOncallLinkRequest,
    responses(
        (status = 200, description = "The link to give to the chat user", body = OncallLinkResponse),
        (status = 400, description = "Invalid chat user id", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not the on-call bot", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError),
        (status = 503, description = "ONCALL_LINK_URL is not configured", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn start_oncall_link_handler(
    _: OncallLinksRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<StartOncallLinkRequest>,
) -> Result<Response<OncallLinkResponse>, ApiError> {
    let base = configured_base(&state)?;
    let chat_user = ChatUserId::from_str(request.chat_user_id.as_str())?;

    let (code, expires_at) = state
        .service
        .start_chat_link(&identity, &chat_user, Utc::now())
        .await?;

    Ok(Response::OK(OncallLinkResponse {
        url: link_url(base, &code)?,
        expires_at,
    }))
}

#[utoipa::path(
    post,
    path = "/oncall/links/{code}/confirm",
    summary = "confirm a chat link as an operator",
    tag = "platform",
    description = "Ties the chat user the code was issued for to the signed-in operator, \
                   replacing any earlier link of either. The code works once.",
    params(OncallLinkConfirmRoute),
    responses(
        (status = 204, description = "Linked"),
        (status = 400, description = "The code is invalid, expired or already used", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not an operator signed in themselves", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn confirm_oncall_link_handler(
    OncallLinkConfirmRoute { code }: OncallLinkConfirmRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    let code = LinkCode::parse(&code)?;

    state
        .service
        .confirm_chat_link(&identity, &code, Utc::now())
        .await?;

    Ok(Response::NoContent)
}

#[utoipa::path(
    delete,
    path = "/oncall/links/discord/{chat_user_id}",
    summary = "unlink a Discord user",
    tag = "platform",
    description = "The bot acting for that same Discord user, or an operator, removes the link.",
    params(OncallDiscordLinkRoute),
    responses(
        (status = 204, description = "Unlinked"),
        (status = 400, description = "Invalid chat user id", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not unlink this user", body = ApiError),
        (status = 404, description = "No such link", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn unlink_oncall_discord_handler(
    OncallDiscordLinkRoute { chat_user_id }: OncallDiscordLinkRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    let chat_user = ChatUserId::from_str(chat_user_id.as_str())?;

    state
        .service
        .unlink_chat_user(&identity, ChatSystem::Discord, &chat_user)
        .await?;

    Ok(Response::NoContent)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        args::Args,
        test_helpers::{app_state, user_identity},
    };

    fn state_with(link_url: Option<&str>) -> AppState {
        let mut args = Args::default();
        args.oncall.link_url = link_url.map(str::to_string);
        AppState {
            args: Arc::new(args),
            ..app_state()
        }
    }

    #[test]
    fn the_code_rides_on_the_configured_url() {
        let code = LinkCode::generate().unwrap();

        let url = link_url("https://console.example/oncall/link", &code).unwrap();

        assert_eq!(
            url,
            format!("https://console.example/oncall/link?code={}", code.expose())
        );
    }

    #[test]
    fn a_url_that_has_a_query_keeps_it() {
        let code = LinkCode::generate().unwrap();

        let url = link_url("https://console.example/link?lang=fr", &code).unwrap();

        assert!(url.starts_with("https://console.example/link?lang=fr&code="));
    }

    #[test]
    fn a_url_that_is_not_one_is_a_configuration_fault() {
        let code = LinkCode::generate().unwrap();

        assert!(matches!(
            link_url("not a url", &code),
            Err(ApiError::ServiceUnavailable { .. })
        ));
    }

    #[tokio::test]
    async fn without_a_base_url_starting_a_link_is_unavailable() {
        for unset in [None, Some("  ")] {
            let result = start_oncall_link_handler(
                OncallLinksRoute,
                State(state_with(unset)),
                Extension(user_identity("bot")),
                Json(StartOncallLinkRequest {
                    chat_user_id: "42".to_string(),
                }),
            )
            .await;

            assert!(matches!(result, Err(ApiError::ServiceUnavailable { .. })));
        }
    }

    #[tokio::test]
    async fn a_chat_user_id_that_is_not_a_snowflake_is_a_bad_request() {
        let result = start_oncall_link_handler(
            OncallLinksRoute,
            State(state_with(Some("https://console.example/link"))),
            Extension(user_identity("bot")),
            Json(StartOncallLinkRequest {
                chat_user_id: "not-a-number".to_string(),
            }),
        )
        .await;

        assert!(matches!(result, Err(ApiError::BadRequest { .. })));
    }

    #[tokio::test]
    async fn a_malformed_code_is_a_bad_request() {
        let result = confirm_oncall_link_handler(
            OncallLinkConfirmRoute {
                code: "short".to_string(),
            },
            State(app_state()),
            Extension(user_identity("someone")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::BadRequest { .. })));
    }
}
