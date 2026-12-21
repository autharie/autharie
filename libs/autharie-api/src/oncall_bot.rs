use autharie_auth::Identity;
use axum::http::{HeaderMap, Method};

use crate::MiddlewareError;

pub const ACTING_FOR_HEADER: &str = "x-autharie-acting-for";

/// Routes the on-call bot may call, below `/platform`. `*` is one path
/// parameter. Each later feature of the bot appends its own lines.
const BOT_ROUTES: &[(&str, &str)] = &[
    ("GET", "oncall/events"),
    ("POST", "oncall/events/ack"),
    ("GET", "oncall/events/cursor"),
];

pub fn admits(method: &Method, path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/platform/") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('/').collect();

    if parts.iter().any(|part| {
        part.is_empty()
            || part.contains('%')
            || part.contains('\\')
            || *part == "."
            || *part == ".."
    }) {
        return false;
    }

    BOT_ROUTES
        .iter()
        .any(|(allowed, pattern)| *allowed == method.as_str() && matches_pattern(pattern, &parts))
}

fn matches_pattern(pattern: &str, parts: &[&str]) -> bool {
    let expected: Vec<&str> = pattern.split('/').collect();
    expected.len() == parts.len()
        && expected
            .iter()
            .zip(parts)
            .all(|(segment, part)| *segment == "*" || segment == part)
}

pub fn admit_oncall_bot(
    identity: &Identity,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<(), MiddlewareError> {
    if !identity.is_oncall_bot() {
        return Ok(());
    }
    if identity.is_operator()
        || identity.is_delegated()
        || headers.contains_key(ACTING_FOR_HEADER)
        || !admits(method, path)
    {
        return Err(MiddlewareError::OncallBotRouteForbidden);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use autharie_auth::{Actor, Client, ONCALL_BOT_ROLE, OPERATOR_ROLE, User};

    use super::*;

    fn client(roles: &[&str], act: Option<Actor>) -> Identity {
        Identity::Client(Client {
            id: "bot".to_string(),
            client_id: "autharie-oncall-bot".to_string(),
            roles: roles.iter().map(|r| r.to_string()).collect(),
            scopes: Vec::new(),
            act,
        })
    }

    fn bot() -> Identity {
        client(&[ONCALL_BOT_ROLE], None)
    }

    fn call(identity: &Identity, method: Method, path: &str) -> Result<(), MiddlewareError> {
        admit_oncall_bot(identity, &HeaderMap::new(), &method, path)
    }

    #[test]
    fn the_feed_routes_are_admitted() {
        assert!(admits(&Method::GET, "/platform/oncall/events"));
        assert!(admits(&Method::POST, "/platform/oncall/events/ack"));
        assert!(admits(&Method::GET, "/platform/oncall/events/cursor"));
    }

    #[test]
    fn a_route_outside_the_list_is_refused() {
        assert!(!admits(&Method::GET, "/platform/signals"));
        assert!(!admits(&Method::GET, "/platform/oncall/events/other"));
        assert!(!admits(&Method::GET, "/organisations"));
        assert!(!admits(&Method::GET, "/platform/oncall/events/"));
    }

    #[test]
    fn the_wrong_method_is_refused() {
        assert!(!admits(&Method::POST, "/platform/oncall/events"));
        assert!(!admits(&Method::GET, "/platform/oncall/events/ack"));
        assert!(!admits(&Method::DELETE, "/platform/oncall/events"));
    }

    #[test]
    fn dot_segments_and_encodings_are_refused() {
        assert!(!admits(&Method::GET, "/platform/oncall/../oncall/events"));
        assert!(!admits(&Method::GET, "/platform/oncall/./events"));
        assert!(!admits(&Method::GET, "/platform/oncall/%2e%2e/events"));
        assert!(!admits(&Method::GET, "/platform/oncall%2fevents"));
        assert!(!admits(&Method::GET, "/platform/oncall\\events"));
        assert!(!admits(&Method::GET, "/platform//oncall/events"));
    }

    #[test]
    fn the_bot_is_let_through_on_its_routes() {
        assert!(call(&bot(), Method::GET, "/platform/oncall/events").is_ok());
    }

    #[test]
    fn the_bot_is_refused_elsewhere() {
        assert!(matches!(
            call(&bot(), Method::GET, "/platform/signals"),
            Err(MiddlewareError::OncallBotRouteForbidden)
        ));
    }

    #[test]
    fn a_bot_that_is_also_an_operator_is_refused() {
        let both = client(&[ONCALL_BOT_ROLE, OPERATOR_ROLE], None);

        assert!(matches!(
            call(&both, Method::GET, "/platform/oncall/events"),
            Err(MiddlewareError::OncallBotRouteForbidden)
        ));
    }

    #[test]
    fn a_delegated_bot_is_refused() {
        let delegated = client(
            &[ONCALL_BOT_ROLE],
            Some(Actor {
                sub: Some("agent".to_string()),
                client_id: None,
            }),
        );

        assert!(matches!(
            call(&delegated, Method::GET, "/platform/oncall/events"),
            Err(MiddlewareError::OncallBotRouteForbidden)
        ));
    }

    #[test]
    fn acting_for_someone_is_refused_for_now() {
        let mut headers = HeaderMap::new();
        headers.insert(ACTING_FOR_HEADER, "someone".parse().unwrap());

        assert!(matches!(
            admit_oncall_bot(&bot(), &headers, &Method::GET, "/platform/oncall/events"),
            Err(MiddlewareError::OncallBotRouteForbidden)
        ));
    }

    #[test]
    fn anyone_else_is_not_concerned() {
        let user = Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "u".to_string(),
            username: "u".to_string(),
            email: None,
            name: None,
            roles: vec![ONCALL_BOT_ROLE.to_string()],
        });

        assert!(call(&user, Method::GET, "/platform/signals").is_ok());
    }
}
