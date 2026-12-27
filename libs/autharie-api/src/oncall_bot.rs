use autharie_auth::{Actor, Identity, OPERATOR_ROLE, User};
use autharie_core::oncall::links::{ChatActor, OperatorSubject};
use axum::http::{HeaderMap, Method};
use std::str::FromStr;

use crate::MiddlewareError;

pub const ACTING_FOR_HEADER: &str = "x-autharie-acting-for";

/// Routes the on-call bot may call, below `/platform`. `*` is one path
/// parameter. Each later feature of the bot appends its own lines.
const BOT_ROUTES: &[(&str, &str)] = &[
    ("GET", "oncall/events"),
    ("POST", "oncall/events/ack"),
    ("GET", "oncall/events/cursor"),
    ("POST", "oncall/links"),
    ("GET", "incidents"),
    ("GET", "incidents/*"),
    ("GET", "signals/*"),
    ("PUT", "incidents/*/links/discord"),
    ("GET", "oncall/now"),
    ("GET", "oncall/schedule"),
    ("GET", "oncall/rotation"),
    ("GET", "incidents/*/postmortem"),
];

/// Routes the bot reaches only while acting for an operator, through the
/// acting header.
const BOT_ACTING_ROUTES: &[(&str, &str)] = &[
    ("DELETE", "oncall/links/discord/*"),
    ("POST", "incidents"),
    ("POST", "incidents/*/take"),
    ("POST", "incidents/*/severity"),
    ("POST", "incidents/*/notes"),
    ("POST", "incidents/*/resolve"),
    ("POST", "signals/*/incident"),
    ("POST", "signals/*/attach"),
    ("POST", "oncall/overrides"),
    ("DELETE", "oncall/overrides/*"),
    ("POST", "oncall/swaps"),
    ("POST", "oncall/swaps/*/accept"),
    ("POST", "oncall/swaps/*/refuse"),
    ("POST", "oncall/pages/*/ack"),
    ("POST", "incidents/*/postmortem/published"),
];

pub fn admits(method: &Method, path: &str) -> bool {
    admits_in(BOT_ROUTES, method, path)
}

pub fn admits_acting(method: &Method, path: &str) -> bool {
    admits_in(BOT_ACTING_ROUTES, method, path)
}

fn admits_in(routes: &[(&str, &str)], method: &Method, path: &str) -> bool {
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

    routes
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

/// Who the bot acts for, when it is the bot and says so. A bot alone reaches
/// `BOT_ROUTES`; a bot acting for someone reaches `BOT_ACTING_ROUTES` and
/// nothing else, so a route is never both.
pub fn admit_oncall_bot(
    identity: &Identity,
    headers: &HeaderMap,
    method: &Method,
    path: &str,
) -> Result<Option<ChatActor>, MiddlewareError> {
    if !identity.is_oncall_bot() {
        return Ok(None);
    }
    if identity.is_operator() || identity.is_delegated() {
        return Err(MiddlewareError::OncallBotRouteForbidden);
    }

    let Some(header) = headers.get(ACTING_FOR_HEADER) else {
        return if admits(method, path) {
            Ok(None)
        } else {
            Err(MiddlewareError::OncallBotRouteForbidden)
        };
    };

    let actor = header
        .to_str()
        .ok()
        .and_then(|value| ChatActor::from_str(value).ok())
        .ok_or(MiddlewareError::MalformedActingHeader)?;

    if admits_acting(method, path) {
        Ok(Some(actor))
    } else {
        Err(MiddlewareError::OncallBotRouteForbidden)
    }
}

/// The identity a request runs as once the bot acts for an operator: that
/// operator, so policies and the fleet audit work unchanged, with the bot
/// recorded as the agent.
pub fn acting_identity(bot: &Identity, actor: &ChatActor, subject: &OperatorSubject) -> Identity {
    Identity::User(User {
        id: subject.as_str().to_string(),
        username: actor.to_string(),
        email: None,
        name: None,
        roles: vec![OPERATOR_ROLE.to_string()],
        scopes: Vec::new(),
        act: Some(Actor {
            sub: None,
            client_id: Some(bot.username().to_string()),
        }),
    })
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

    fn call(
        identity: &Identity,
        method: Method,
        path: &str,
    ) -> Result<Option<ChatActor>, MiddlewareError> {
        admit_oncall_bot(identity, &HeaderMap::new(), &method, path)
    }

    #[test]
    fn the_feed_routes_are_admitted() {
        assert!(admits(&Method::GET, "/platform/oncall/events"));
        assert!(admits(&Method::POST, "/platform/oncall/events/ack"));
        assert!(admits(&Method::GET, "/platform/oncall/events/cursor"));
    }

    #[test]
    fn the_bot_reads_incidents_and_signals_and_records_discord_links() {
        assert!(admits(&Method::GET, "/platform/incidents"));
        assert!(admits(&Method::GET, "/platform/incidents/abc"));
        assert!(admits(&Method::GET, "/platform/signals/abc"));
        assert!(admits(
            &Method::PUT,
            "/platform/incidents/abc/links/discord"
        ));
        assert!(!admits(&Method::POST, "/platform/incidents"));
        assert!(!admits(&Method::GET, "/platform/incidents/abc/take"));
        assert!(!admits(&Method::PUT, "/platform/incidents/abc/links/slack"));
        assert!(!admits(&Method::PUT, "/platform/incidents/abc"));
    }

    #[test]
    fn every_write_on_an_incident_needs_the_acting_header() {
        for path in [
            "/platform/incidents",
            "/platform/incidents/abc/take",
            "/platform/incidents/abc/severity",
            "/platform/incidents/abc/notes",
            "/platform/incidents/abc/resolve",
            "/platform/signals/abc/incident",
            "/platform/signals/abc/attach",
        ] {
            assert!(admits_acting(&Method::POST, path), "{path}");
            assert!(!admits(&Method::POST, path), "{path}");
            assert!(matches!(
                call(&bot(), Method::POST, path),
                Err(MiddlewareError::OncallBotRouteForbidden)
            ));
            assert!(matches!(
                acting(&bot(), "discord:42", Method::POST, path),
                Ok(Some(_))
            ));
        }
    }

    #[test]
    fn the_bot_reads_the_schedule_and_changes_it_only_for_someone() {
        for path in [
            "/platform/oncall/now",
            "/platform/oncall/schedule",
            "/platform/oncall/rotation",
        ] {
            assert!(admits(&Method::GET, path), "{path}");
            assert!(!admits_acting(&Method::GET, path), "{path}");
        }
        for (method, path) in [
            (Method::POST, "/platform/oncall/overrides"),
            (Method::DELETE, "/platform/oncall/overrides/abc"),
            (Method::POST, "/platform/oncall/swaps"),
            (Method::POST, "/platform/oncall/swaps/abc/accept"),
            (Method::POST, "/platform/oncall/swaps/abc/refuse"),
        ] {
            assert!(admits_acting(&method, path), "{path}");
            assert!(!admits(&method, path), "{path}");
        }
        assert!(!admits(&Method::PUT, "/platform/oncall/rotation"));
        assert!(!admits_acting(&Method::PUT, "/platform/oncall/rotation"));
    }

    #[test]
    fn the_bot_reads_a_postmortem_and_marks_it_published_only_for_someone() {
        let read = "/platform/incidents/abc/postmortem";
        assert!(admits(&Method::GET, read));
        assert!(!admits_acting(&Method::GET, read));
        assert!(!admits(&Method::POST, read));

        let publish = "/platform/incidents/abc/postmortem/published";
        assert!(admits_acting(&Method::POST, publish));
        assert!(!admits(&Method::POST, publish));
    }

    #[test]
    fn the_bot_acknowledges_a_page_only_for_someone() {
        let path = "/platform/oncall/pages/abc/ack";

        assert!(admits_acting(&Method::POST, path));
        assert!(!admits(&Method::POST, path));
        assert!(!admits_acting(&Method::GET, path));
    }

    #[test]
    fn the_acting_bot_cannot_read_or_link() {
        assert!(!admits_acting(&Method::GET, "/platform/incidents/abc"));
        assert!(!admits_acting(
            &Method::PUT,
            "/platform/incidents/abc/links/discord"
        ));
        assert!(!admits_acting(
            &Method::POST,
            "/platform/incidents/abc/links/discord"
        ));
        assert!(!admits_acting(&Method::POST, "/platform/signals/abc"));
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
        assert!(matches!(
            call(&bot(), Method::GET, "/platform/oncall/events"),
            Ok(None)
        ));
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

    fn acting(
        identity: &Identity,
        value: &str,
        method: Method,
        path: &str,
    ) -> Result<Option<ChatActor>, MiddlewareError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACTING_FOR_HEADER, value.parse().unwrap());
        admit_oncall_bot(identity, &headers, &method, path)
    }

    #[test]
    fn starting_a_link_is_for_the_bot_alone() {
        assert!(matches!(
            call(&bot(), Method::POST, "/platform/oncall/links"),
            Ok(None)
        ));
        assert!(matches!(
            acting(&bot(), "discord:42", Method::POST, "/platform/oncall/links"),
            Err(MiddlewareError::OncallBotRouteForbidden)
        ));
    }

    #[test]
    fn unlinking_needs_the_acting_header() {
        let path = "/platform/oncall/links/discord/42";

        assert!(matches!(
            call(&bot(), Method::DELETE, path),
            Err(MiddlewareError::OncallBotRouteForbidden)
        ));
        let actor = acting(&bot(), "discord:42", Method::DELETE, path)
            .unwrap()
            .expect("acting");
        assert_eq!(actor.to_string(), "discord:42");
    }

    #[test]
    fn acting_routes_are_not_reachable_with_the_wrong_method_or_path() {
        assert!(!admits_acting(
            &Method::GET,
            "/platform/oncall/links/discord/42"
        ));
        assert!(!admits_acting(
            &Method::DELETE,
            "/platform/oncall/links/slack/42"
        ));
        assert!(!admits_acting(
            &Method::DELETE,
            "/platform/oncall/links/discord/42/x"
        ));
        assert!(!admits_acting(
            &Method::DELETE,
            "/platform/oncall/links/discord/%34"
        ));
        assert!(!admits(
            &Method::DELETE,
            "/platform/oncall/links/discord/42"
        ));
    }

    #[test]
    fn a_malformed_acting_header_is_a_bad_request() {
        let path = "/platform/oncall/links/discord/42";

        for value in [
            "",
            "42",
            "discord:",
            "discord:4x",
            "slack:42",
            "discord:42 ",
        ] {
            assert!(
                matches!(
                    acting(&bot(), value, Method::DELETE, path),
                    Err(MiddlewareError::MalformedActingHeader)
                ),
                "{value:?}"
            );
        }

        let mut headers = HeaderMap::new();
        headers.insert(
            ACTING_FOR_HEADER,
            axum::http::HeaderValue::from_bytes(b"discord:\xff").unwrap(),
        );
        assert!(matches!(
            admit_oncall_bot(&bot(), &headers, &Method::DELETE, path),
            Err(MiddlewareError::MalformedActingHeader)
        ));
    }

    #[test]
    fn a_header_from_someone_who_is_not_the_bot_changes_nothing() {
        let user = Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "u".to_string(),
            username: "u".to_string(),
            email: None,
            name: None,
            roles: Vec::new(),
        });

        assert!(matches!(
            acting(&user, "discord:42", Method::GET, "/platform/signals"),
            Ok(None)
        ));
    }

    #[test]
    fn the_acting_identity_is_the_operator_with_the_bot_as_agent() {
        let actor = ChatActor::from_str("discord:42").unwrap();
        let subject = OperatorSubject::from_str("op-1").unwrap();

        let identity = acting_identity(&bot(), &actor, &subject);

        assert!(identity.is_user());
        assert_eq!(identity.id(), "op-1");
        assert_eq!(identity.username(), "discord:42");
        assert!(identity.is_operator());
        assert!(identity.scopes().is_empty());
        assert_eq!(
            identity.actor().and_then(|act| act.client_id.as_deref()),
            Some("autharie-oncall-bot")
        );
        assert_eq!(identity.actor().and_then(|act| act.sub.as_deref()), None);
        assert!(!identity.is_oncall_bot());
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

        assert!(matches!(
            call(&user, Method::GET, "/platform/signals"),
            Ok(None)
        ));
    }
}
