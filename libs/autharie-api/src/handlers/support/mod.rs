use axum::{Router, middleware::from_fn_with_state};
use axum_extra::routing::RouterExt;
use utoipa::OpenApi;

use crate::{
    handlers::support::tickets::{
        __path_create_ticket_handler, __path_get_ticket_handler, __path_list_tickets_handler,
        __path_reopen_ticket_handler, __path_reply_ticket_handler, __path_resolve_ticket_handler,
        create_ticket_handler, get_ticket_handler, list_tickets_handler, reopen_ticket_handler,
        reply_ticket_handler, resolve_ticket_handler,
    },
    router::service_auth_middleware,
    state::AppState,
};

pub mod tickets;

#[derive(OpenApi)]
#[openapi(
    paths(
        create_ticket_handler,
        list_tickets_handler,
        get_ticket_handler,
        reply_ticket_handler,
        resolve_ticket_handler,
        reopen_ticket_handler,
    ),
    tags(
        (name = "support", description = "How an organisation asks Autharie's support for help.")
    )
)]
pub struct SupportApiDoc;

pub fn support_routes(app_state: AppState) -> Router<AppState> {
    Router::new()
        .typed_post(create_ticket_handler)
        .typed_get(list_tickets_handler)
        .typed_get(get_ticket_handler)
        .typed_post(reply_ticket_handler)
        .typed_post(resolve_ticket_handler)
        .typed_post(reopen_ticket_handler)
        .layer(from_fn_with_state(
            app_state.clone(),
            service_auth_middleware,
        ))
}

#[cfg(test)]
mod tests {
    use super::support_routes;
    use crate::test_helpers::app_state;

    #[tokio::test]
    async fn support_routes_builds() {
        let _router = support_routes(app_state());
    }
}
