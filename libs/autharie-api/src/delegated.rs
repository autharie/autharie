use axum::http::Method;
use uuid::Uuid;

#[derive(Clone, Copy)]
enum Segment {
    Literal(&'static str),
    Organisation,
    Param,
}

use Segment::{Literal, Organisation, Param};

const USER_ORGANISATIONS: &[Segment] =
    &[Literal("users"), Literal("@me"), Literal("organisations")];

const ALLOWLIST: &[(&str, &[Segment])] = &[
    ("GET", USER_ORGANISATIONS),
    (
        "GET",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
        ],
    ),
    (
        "GET",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
            Param,
        ],
    ),
    (
        "GET",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
            Param,
            Literal("availability"),
        ],
    ),
    (
        "GET",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
            Param,
            Literal("usage-metrics"),
            Param,
        ],
    ),
    (
        "GET",
        &[
            Literal("organisations"),
            Organisation,
            Literal("logs"),
            Literal("search"),
        ],
    ),
    (
        "GET",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
            Param,
            Literal("backups"),
        ],
    ),
    (
        "POST",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
        ],
    ),
    (
        "POST",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
            Param,
            Literal("upgrade"),
        ],
    ),
    (
        "GET",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
            Param,
            Literal("webhooks"),
        ],
    ),
    (
        "POST",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
            Param,
            Literal("webhooks"),
        ],
    ),
    (
        "DELETE",
        &[
            Literal("organisations"),
            Organisation,
            Literal("deployments"),
            Param,
            Literal("webhooks"),
            Param,
        ],
    ),
];

/// Backoffice routes an operator's agent may call, below `/platform`. `*` is one
/// path parameter. Deletions, announcement publication, data plane changes and
/// plan changes stay with a human, and exit surveys stay out of reach because
/// their comments are free text written by customers.
const PLATFORM: &[(&str, &str)] = &[
    ("GET", "activity"),
    ("GET", "announcements"),
    ("POST", "announcements"),
    ("PATCH", "announcements/*"),
    ("PUT", "announcements/*/image"),
    ("GET", "audit-log"),
    ("GET", "dataplanes/shape-options"),
    ("GET", "dataplanes/upgrades"),
    ("GET", "dataplanes/versions"),
    ("GET", "dataplanes/*/organisations"),
    ("GET", "deployments"),
    ("GET", "deployments/*/downtime"),
    ("GET", "deployments/*/uptime"),
    ("GET", "features"),
    ("PUT", "features/*"),
    ("GET", "locations"),
    ("PUT", "locations/*/*"),
    ("GET", "offers"),
    ("POST", "offers"),
    ("PUT", "offers/*"),
    ("GET", "organisations"),
    ("GET", "organisations/*"),
    ("GET", "organisations/*/features"),
    ("PUT", "organisations/*/features/*"),
    ("GET", "organisations/*/offers"),
    ("PUT", "organisations/*/offers/*"),
    ("GET", "organisations/*/organisation-quotas"),
    ("PUT", "organisations/*/organisation-quotas/*"),
    ("GET", "organisations/*/quotas"),
    ("PUT", "organisations/*/quotas/*"),
    ("GET", "organisations/*/revenue"),
    ("GET", "revenue"),
    ("GET", "rights"),
    ("GET", "signals"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    UserOrganisations,
    Organisation(Uuid),
    /// A backoffice route, open to the agent of an operator only.
    Platform,
}

fn matches(
    allowed_method: &str,
    segments: &[Segment],
    method: &Method,
    parts: &[&str],
) -> Option<Target> {
    if allowed_method != method.as_str() || segments.len() != parts.len() {
        return None;
    }

    let mut organisation = None;
    for (segment, part) in segments.iter().zip(parts) {
        match segment {
            Literal(expected) if expected == part => {}
            Param if !part.is_empty() => {}
            Organisation => organisation = Some(Uuid::parse_str(part).ok()?),
            _ => return None,
        }
    }

    Some(match organisation {
        Some(id) => Target::Organisation(id),
        None => Target::UserOrganisations,
    })
}

pub fn classify(method: &Method, path: &str) -> Option<Target> {
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();

    if let Some(("platform", rest)) = parts.split_first().map(|(head, rest)| (*head, rest)) {
        return PLATFORM
            .iter()
            .any(|(allowed, pattern)| *allowed == method.as_str() && matches_pattern(pattern, rest))
            .then_some(Target::Platform);
    }

    ALLOWLIST
        .iter()
        .find_map(|(allowed, segments)| matches(allowed, segments, method, &parts))
}

fn matches_pattern(pattern: &str, parts: &[&str]) -> bool {
    let expected: Vec<&str> = pattern.split('/').collect();
    expected.len() == parts.len()
        && expected
            .iter()
            .zip(parts)
            .all(|(segment, part)| match *segment {
                "*" => !part.is_empty(),
                literal => literal == *part,
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORG: &str = "6f1c1b0e-5a53-4b9b-8d1e-0a5f3f1f9c11";
    const DEP: &str = "0b9a7a52-2d35-4a6f-9a0e-3c3a5f6d7e88";

    fn org() -> Uuid {
        Uuid::parse_str(ORG).unwrap()
    }

    #[test]
    fn the_organisation_list_is_reachable() {
        assert_eq!(
            classify(&Method::GET, "/users/@me/organisations"),
            Some(Target::UserOrganisations)
        );
    }

    #[test]
    fn every_route_the_mcp_server_calls_is_reachable() {
        let reachable = [
            (Method::GET, format!("/organisations/{ORG}/deployments")),
            (
                Method::GET,
                format!("/organisations/{ORG}/deployments/{DEP}"),
            ),
            (
                Method::GET,
                format!("/organisations/{ORG}/deployments/{DEP}/availability"),
            ),
            (
                Method::GET,
                format!("/organisations/{ORG}/deployments/{DEP}/usage-metrics/cpu"),
            ),
            (Method::GET, format!("/organisations/{ORG}/logs/search")),
            (
                Method::GET,
                format!("/organisations/{ORG}/deployments/{DEP}/backups"),
            ),
            (Method::POST, format!("/organisations/{ORG}/deployments")),
            (
                Method::POST,
                format!("/organisations/{ORG}/deployments/{DEP}/upgrade"),
            ),
            (
                Method::GET,
                format!("/organisations/{ORG}/deployments/{DEP}/webhooks"),
            ),
            (
                Method::POST,
                format!("/organisations/{ORG}/deployments/{DEP}/webhooks"),
            ),
            (
                Method::DELETE,
                format!("/organisations/{ORG}/deployments/{DEP}/webhooks/{DEP}"),
            ),
        ];

        for (method, path) in reachable {
            assert_eq!(
                classify(&method, &path),
                Some(Target::Organisation(org())),
                "{method} {path}"
            );
        }
    }

    #[test]
    fn a_delegated_token_cannot_change_the_organisation() {
        for method in [Method::PATCH, Method::PUT, Method::POST, Method::DELETE] {
            assert_eq!(
                classify(&method, &format!("/organisations/{ORG}")),
                None,
                "{method}"
            );
        }
        assert_eq!(
            classify(&Method::GET, &format!("/organisations/{ORG}")),
            None
        );
    }

    #[test]
    fn an_agent_cannot_reach_the_agent_routes_so_it_cannot_edit_its_own_policies() {
        let paths = [
            format!("/organisations/{ORG}/deployments/{DEP}/agents"),
            format!("/organisations/{ORG}/deployments/{DEP}/agents/policies"),
            format!("/organisations/{ORG}/deployments/{DEP}/agents/policies/{DEP}"),
            format!("/organisations/{ORG}/deployments/{DEP}/agents/decisions"),
            format!("/organisations/{ORG}/deployments/{DEP}/agents/servers"),
            format!("/organisations/{ORG}/deployments/{DEP}/agents/servers/{DEP}"),
            format!("/organisations/{ORG}/deployments/{DEP}/agents/servers/{DEP}/discover"),
        ];

        for path in paths {
            for method in [
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
            ] {
                assert_eq!(classify(&method, &path), None, "{method} {path}");
            }
        }
    }

    #[test]
    fn the_method_must_match() {
        assert_eq!(
            classify(
                &Method::DELETE,
                &format!("/organisations/{ORG}/deployments/{DEP}")
            ),
            None
        );
        assert_eq!(
            classify(
                &Method::PATCH,
                &format!("/organisations/{ORG}/deployments/{DEP}")
            ),
            None
        );
        assert_eq!(classify(&Method::POST, "/users/@me/organisations"), None);
        assert_eq!(
            classify(
                &Method::POST,
                &format!("/organisations/{ORG}/deployments/{DEP}/backups")
            ),
            None
        );
    }

    #[test]
    fn routes_the_mcp_server_does_not_call_are_closed() {
        let closed = [
            format!("/organisations/{ORG}/members"),
            format!("/organisations/{ORG}/roles"),
            format!("/organisations/{ORG}/invitations"),
            format!("/organisations/{ORG}/billing/account"),
            format!("/organisations/{ORG}/cloud-credentials"),
            format!("/organisations/{ORG}/audit-log"),
            format!("/organisations/{ORG}/deployments/{DEP}/upgrade/extra"),
            format!("/organisations/{ORG}/deployments/{DEP}/iam-settings"),
            "/users/@me".to_string(),
            "/organisations".to_string(),
            "/".to_string(),
            String::new(),
        ];

        for path in closed {
            assert_eq!(classify(&Method::GET, &path), None, "GET {path}");
            assert_eq!(classify(&Method::POST, &path), None, "POST {path}");
        }
    }

    #[test]
    fn a_path_that_names_no_organisation_is_closed() {
        for path in [
            "/organisations/not-a-uuid/deployments",
            "/organisations/../deployments",
            "/organisations//deployments",
        ] {
            assert_eq!(classify(&Method::GET, path), None, "{path}");
        }
    }

    #[test]
    fn a_trailing_slash_or_an_empty_parameter_is_closed() {
        assert_eq!(
            classify(&Method::GET, &format!("/organisations/{ORG}/deployments/")),
            None
        );
        assert_eq!(
            classify(
                &Method::GET,
                &format!("/organisations/{ORG}/deployments//backups")
            ),
            None
        );
    }

    #[test]
    fn the_backoffice_routes_an_operator_uses_are_reachable() {
        let reachable = [
            (Method::GET, "/platform/offers".to_owned()),
            (Method::POST, "/platform/offers".to_owned()),
            (Method::PUT, "/platform/offers/dev".to_owned()),
            (Method::PUT, "/platform/locations/ovh/sbg5".to_owned()),
            (Method::GET, format!("/platform/organisations/{ORG}")),
            (
                Method::PUT,
                format!("/platform/organisations/{ORG}/quotas/deployments"),
            ),
            (Method::GET, "/platform/revenue".to_owned()),
            (Method::GET, "/platform/audit-log".to_owned()),
        ];

        for (method, path) in reachable {
            assert_eq!(
                classify(&method, &path),
                Some(Target::Platform),
                "{method} {path}"
            );
        }
    }

    #[test]
    fn the_backoffice_routes_left_to_a_human_are_closed() {
        let closed = [
            (Method::DELETE, "/platform/offers/dev".to_owned()),
            (Method::DELETE, "/platform/locations/ovh/sbg5".to_owned()),
            (Method::DELETE, format!("/platform/announcements/{DEP}")),
            (
                Method::PUT,
                format!("/platform/announcements/{DEP}/publication"),
            ),
            (Method::POST, "/platform/dataplanes".to_owned()),
            (Method::POST, "/platform/dataplanes/upgrade".to_owned()),
            (Method::PUT, format!("/platform/dataplanes/{DEP}/shape")),
            (Method::PUT, format!("/platform/organisations/{ORG}/plan")),
            (Method::GET, "/platform/exit-surveys".to_owned()),
            (Method::GET, "/platform".to_owned()),
            (Method::GET, "/platform/offers/".to_owned()),
            (Method::PUT, "/platform/locations/ovh/".to_owned()),
        ];

        for (method, path) in closed {
            assert_eq!(classify(&method, &path), None, "{method} {path}");
        }
    }
}
