use autharie_auth::ApiToken;

const ORGANISATIONS: &str = "organisations";
const TOKEN_ROUTES: &str = "api-tokens";

pub fn admits(token: &ApiToken, path: &str) -> bool {
    let organisation = token.organisation_id.to_string();
    let mut segments = path.split('/');

    if segments.next() != Some("") {
        return false;
    }
    if segments.next() != Some(ORGANISATIONS) {
        return false;
    }
    if segments.next() != Some(organisation.as_str()) {
        return false;
    }

    let rest: Vec<&str> = segments.collect();

    let Some(first) = rest.first() else {
        return false;
    };
    if first.is_empty() || first.eq_ignore_ascii_case(TOKEN_ROUTES) {
        return false;
    }

    rest.iter().all(|segment| {
        !segment.contains('%')
            && !segment.contains('\\')
            && *segment != "."
            && *segment != ".."
            && !segment.eq_ignore_ascii_case(TOKEN_ROUTES)
    })
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    const ORG: Uuid = Uuid::from_u128(0x6f1c1b0e5a534b9b8d1e0a5f3f1f9c11);
    const OTHER: Uuid = Uuid::from_u128(0x6f1c1b0e5a534b9b8d1e0a5f3f1f9c12);

    fn token() -> ApiToken {
        ApiToken::new(
            Uuid::from_u128(1),
            ORG,
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            "ci".to_string(),
        )
    }

    fn admitted(path: &str) -> bool {
        admits(&token(), path)
    }

    #[test]
    fn a_route_of_its_own_organisation_is_admitted() {
        assert!(admitted(&format!("/organisations/{ORG}/deployments")));
        assert!(admitted(&format!("/organisations/{ORG}/members")));
        assert!(admitted(&format!(
            "/organisations/{ORG}/deployments/{OTHER}/backups"
        )));
    }

    #[test]
    fn another_organisation_is_refused() {
        assert!(!admitted(&format!("/organisations/{OTHER}/deployments")));
    }

    #[test]
    fn the_organisation_itself_and_its_bare_prefix_are_refused() {
        assert!(!admitted(&format!("/organisations/{ORG}")));
        assert!(!admitted(&format!("/organisations/{ORG}/")));
        assert!(!admitted("/organisations"));
        assert!(!admitted("/organisations/"));
    }

    #[test]
    fn user_platform_and_data_plane_routes_are_refused() {
        assert!(!admitted("/users/@me"));
        assert!(!admitted("/users/@me/organisations"));
        assert!(!admitted("/platform/organisations"));
        assert!(!admitted("/platform/estate"));
        assert!(!admitted("/dataplanes/heartbeat"));
        assert!(!admitted("/actions"));
        assert!(!admitted("/"));
        assert!(!admitted(""));
    }

    #[test]
    fn the_token_routes_and_everything_below_are_refused() {
        assert!(!admitted(&format!("/organisations/{ORG}/api-tokens")));
        assert!(!admitted(&format!("/organisations/{ORG}/api-tokens/")));
        assert!(!admitted(&format!(
            "/organisations/{ORG}/api-tokens/{OTHER}"
        )));
        assert!(!admitted(&format!("/organisations/{ORG}/API-Tokens")));
        assert!(!admitted(&format!(
            "/organisations/{ORG}/deployments/api-tokens"
        )));
    }

    #[test]
    fn a_longer_or_decorated_organisation_segment_is_not_its_organisation() {
        assert!(!admitted(&format!("/organisations/{ORG}x/deployments")));
        assert!(!admitted(&format!("/organisations/x{ORG}/deployments")));
        assert!(!admitted(&format!("/organisations/{ORG}.json/deployments")));
        assert!(!admitted(&format!(
            "/organisations/{}/deployments",
            ORG.to_string().to_uppercase()
        )));
        assert!(!admitted(&format!(
            "/organisations/{}/deployments",
            ORG.simple()
        )));
    }

    #[test]
    fn percent_encoding_is_refused_anywhere() {
        assert!(!admitted(
            "/organisations/%36f1c1b0e-5a53-4b9b-8d1e-0a5f3f1f9c11/deployments"
        ));
        assert!(!admitted(&format!("/organisations/{ORG}/%61pi-tokens")));
        assert!(!admitted(&format!(
            "/organisations/{ORG}/deployments/%2e%2e"
        )));
        assert!(!admitted(&format!("/organisations/{ORG}%2Fapi-tokens")));
        assert!(!admitted(&format!("/%6frganisations/{ORG}/deployments")));
    }

    #[test]
    fn dot_segments_and_odd_slashes_are_refused() {
        assert!(!admitted(&format!(
            "/organisations/{ORG}/../{OTHER}/deployments"
        )));
        assert!(!admitted(&format!("/organisations/{ORG}/./deployments")));
        assert!(!admitted(&format!(
            "/organisations/{ORG}/deployments/../../../users/@me"
        )));
        assert!(!admitted(&format!("//organisations/{ORG}/deployments")));
        assert!(!admitted(&format!("/organisations//{ORG}/deployments")));
        assert!(!admitted(&format!("/organisations/{ORG}//api-tokens")));
        assert!(!admitted(&format!("/organisations/{ORG}\\..\\deployments")));
        assert!(!admitted(&format!("organisations/{ORG}/deployments")));
    }
}
