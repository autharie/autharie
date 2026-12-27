use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{IamResult, PageDetail, PageRef};
use crate::domain::iam::{IamError, IamOperation, PageTree, PortalPageType};

use crate::infrastructure::ferriskey_agents::{Caller, failure, segment};
use crate::infrastructure::ferriskey_webhooks::{ApiFailure, ApiRequest};

const THEME_NOT_FOUND: &str = "The theme was not found.";

fn into_error(error: AgentsError) -> IamError {
    match error {
        AgentsError::Retry { message } => IamError::Retry { message },
        AgentsError::Rejected { message } => IamError::Rejected { message },
        AgentsError::NotFound => IamError::rejected("the realm was not found"),
    }
}

pub(super) fn theme_failure(error: ApiFailure) -> IamError {
    match error {
        ApiFailure::Rejected { status: 404, .. } => IamError::rejected(THEME_NOT_FOUND),
        other => into_error(failure(other)),
    }
}

pub(super) fn malformed() -> IamError {
    IamError::rejected("FerrisKey answered a portal theme in a shape the operator does not know")
}

pub(super) async fn send<C: Caller>(caller: &C, request: ApiRequest) -> Result<Value, IamError> {
    caller
        .call(&request)
        .await
        .map_err(|error| into_error(failure(error)))
}

pub(super) async fn send_to_theme<C: Caller>(
    caller: &C,
    request: ApiRequest,
) -> Result<Value, IamError> {
    caller.call(&request).await.map_err(theme_failure)
}

pub(super) fn portal_path(realm: &str) -> Result<String, IamError> {
    Ok(format!(
        "/realms/{}/portal",
        segment(realm).map_err(into_error)?
    ))
}

pub(super) fn theme_path(realm: &str, theme_id: Uuid) -> Result<String, IamError> {
    Ok(format!(
        "{}/themes/{}",
        portal_path(realm)?,
        theme_id.hyphenated()
    ))
}

pub(super) fn node(body: &Value) -> &Value {
    if body["data"].is_object() {
        &body["data"]
    } else {
        body
    }
}

pub(super) fn page_path(
    realm: &str,
    theme_id: Uuid,
    page_type: PortalPageType,
) -> Result<String, IamError> {
    Ok(format!(
        "{}/pages/{}",
        theme_path(realm, theme_id)?,
        page_type.as_str()
    ))
}

pub(super) async fn put_page<C: Caller>(
    caller: &C,
    realm: &str,
    theme_id: Uuid,
    page_type: PortalPageType,
    tree: &PageTree,
) -> Result<Value, IamError> {
    send_to_theme(
        caller,
        ApiRequest::new(Method::PUT, page_path(realm, theme_id, page_type)?)
            .body(json!({ "tree": tree.as_value() })),
    )
    .await
}

async fn get<C: Caller>(
    caller: &C,
    realm: &str,
    theme_id: Uuid,
    page_type: PortalPageType,
) -> Result<PageDetail, IamError> {
    let body = send_to_theme(
        caller,
        ApiRequest::new(Method::GET, theme_path(realm, theme_id)?),
    )
    .await?;
    let pages = &node(&body)["pages"];
    if !pages.is_object() {
        return Err(malformed());
    }
    let tree = &pages[page_type.theme_key()];

    Ok(PageDetail {
        page_type: page_type.as_str().to_string(),
        tree: if tree.is_array() {
            tree.clone()
        } else {
            json!([])
        },
    })
}

pub(super) async fn run<C: Caller>(
    caller: &C,
    realm: &str,
    operation: &IamOperation,
) -> Result<IamResult, IamError> {
    match operation {
        IamOperation::PortalPagesGet {
            theme_id,
            page_type,
        } => get(caller, realm, *theme_id, *page_type)
            .await
            .map(|detail| IamResult::Page(Box::new(detail))),
        IamOperation::PortalPagesPut {
            theme_id,
            page_type,
            tree,
        } => {
            put_page(caller, realm, *theme_id, *page_type, tree).await?;
            Ok(IamResult::PageRef(PageRef {
                page_type: page_type.as_str().to_string(),
            }))
        }
        _ => Err(IamError::rejected("not a portal page operation")),
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::*;

    const THEME: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a55";
    const OTHER: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a66";

    type Logged = (Method, String, Option<Value>);

    struct Fake {
        log: Mutex<Vec<Logged>>,
        pages: Value,
        wrapped: bool,
        failure: Option<ApiFailure>,
        failing_put: Option<ApiFailure>,
    }

    impl Fake {
        fn new(pages: Value) -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                pages,
                wrapped: false,
                failure: None,
                failing_put: None,
            }
        }

        fn wrapping(mut self) -> Self {
            self.wrapped = true;
            self
        }

        fn failing(mut self, failure: ApiFailure) -> Self {
            self.failure = Some(failure);
            self
        }

        fn failing_page_put(mut self, failure: ApiFailure) -> Self {
            self.failing_put = Some(failure);
            self
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|(method, path, _)| {
                    (
                        method.to_string(),
                        path.trim_start_matches("/realms/acme").to_string(),
                    )
                })
                .collect()
        }

        fn bodies(&self) -> Vec<Option<Value>> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|call| call.2.clone())
                .collect()
        }
    }

    impl Caller for Fake {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            self.log.lock().unwrap().push((
                request.method.clone(),
                request.path.clone(),
                request.body.clone(),
            ));
            if let Some(failure) = &self.failure {
                return Err(failure.clone());
            }
            let path = request.path.trim_start_matches("/realms/acme");
            if path == format!("/portal/themes/{THEME}") && request.method == Method::GET {
                let theme = json!({ "id": THEME, "pages": self.pages });
                return Ok(if self.wrapped {
                    json!({ "data": theme })
                } else {
                    theme
                });
            }
            if path.starts_with(&format!("/portal/themes/{THEME}/pages/"))
                && request.method == Method::PUT
            {
                if let Some(failure) = &self.failing_put {
                    return Err(failure.clone());
                }
                return Ok(json!({ "data": { "id": THEME } }));
            }
            Err(ApiFailure::Rejected {
                status: 404,
                message: "not found".to_string(),
            })
        }
    }

    fn op(body: Value) -> IamOperation {
        IamOperation::from_str(body.to_string().as_str()).unwrap()
    }

    fn out(result: &IamResult) -> Value {
        serde_json::from_slice(&result.to_json().unwrap()).unwrap()
    }

    fn pair(method: &str, path: &str) -> (String, String) {
        (method.to_string(), path.to_string())
    }

    fn get(page_type: &str) -> IamOperation {
        op(json!({ "type": "portal_pages.get", "theme_id": THEME, "page_type": page_type }))
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_get_answers_the_tree_of_the_named_theme() {
        let tree = json!([{ "type": "box", "children": [] }]);
        let fake = Fake::new(json!({ "forgotPassword": tree }));

        let result = run(&fake, "acme", &get("forgot_password")).await.unwrap();

        assert_eq!(
            fake.calls(),
            [pair("GET", &format!("/portal/themes/{THEME}"))]
        );
        assert_eq!(
            out(&result),
            json!({ "page_type": "forgot_password", "tree": tree })
        );
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_get_answers_an_empty_array_when_there_is_no_tree() {
        for pages in [json!({ "login": null }), json!({}), json!({ "login": {} })] {
            let fake = Fake::new(pages);

            assert_eq!(
                out(&run(&fake, "acme", &get("login")).await.unwrap()),
                json!({ "page_type": "login", "tree": [] })
            );
        }
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_get_reads_an_answer_wrapped_in_data() {
        let tree = json!([{ "type": "box" }]);
        let fake = Fake::new(json!({ "login": tree })).wrapping();

        let result = run(&fake, "acme", &get("login")).await.unwrap();

        assert_eq!(out(&result)["tree"], tree);
    }

    #[tokio::test]
    async fn spec_themes_13_a_put_goes_to_the_named_theme_and_to_nothing_else() {
        let tree = json!([{ "type": "box", "children": [] }]);
        let fake = Fake::new(json!({}));

        let result = run(
            &fake,
            "acme",
            &op(json!({
                "type": "portal_pages.put", "theme_id": THEME, "page_type": "totp_setup",
                "tree": tree
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [pair(
                "PUT",
                &format!("/portal/themes/{THEME}/pages/totp_setup")
            )]
        );
        assert_eq!(fake.bodies(), [Some(json!({ "tree": tree }))]);
        assert_eq!(out(&result), json!({ "page_type": "totp_setup" }));
    }

    #[tokio::test]
    async fn spec_themes_13_a_put_on_another_theme_never_touches_the_first() {
        let fake = Fake::new(json!({}));

        let error = run(
            &fake,
            "acme",
            &op(json!({
                "type": "portal_pages.put", "theme_id": OTHER, "page_type": "login",
                "tree": []
            })),
        )
        .await
        .unwrap_err();

        assert_eq!(error, IamError::rejected("The theme was not found."));
        assert_eq!(
            fake.calls(),
            [pair("PUT", &format!("/portal/themes/{OTHER}/pages/login"))]
        );
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_ferriskey_refusal_comes_back_with_its_message() {
        let body = op(json!({
            "type": "portal_pages.put", "theme_id": THEME, "page_type": "login", "tree": []
        }));
        let unprocessable = Fake::new(json!({})).failing_page_put(ApiFailure::Rejected {
            status: 422,
            message: "the page needs a submit button".to_string(),
        });
        let bad = Fake::new(json!({})).failing_page_put(ApiFailure::Rejected {
            status: 400,
            message: "unsafe style value".to_string(),
        });

        assert_eq!(
            run(&unprocessable, "acme", &body).await.unwrap_err(),
            IamError::rejected("the page needs a submit button")
        );
        assert_eq!(
            run(&bad, "acme", &body).await.unwrap_err(),
            IamError::rejected("unsafe style value")
        );
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_failure_keeps_its_meaning() {
        let body = get("login");
        let not_found = Fake::new(json!({})).failing(ApiFailure::Rejected {
            status: 404,
            message: "gone".to_string(),
        });
        let down = Fake::new(json!({})).failing(ApiFailure::Retry("FerrisKey is down".to_string()));
        let denied = Fake::new(json!({})).failing(ApiFailure::Unauthorized);

        assert_eq!(
            run(&not_found, "acme", &body).await.unwrap_err(),
            IamError::rejected("The theme was not found.")
        );
        assert_eq!(
            run(&down, "acme", &body).await.unwrap_err(),
            IamError::Retry {
                message: "FerrisKey is down".to_string()
            }
        );
        assert!(run(&denied, "acme", &body).await.unwrap_err().is_retry());
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_realm_that_is_not_a_segment_makes_no_call() {
        let fake = Fake::new(json!({}));

        let error = run(&fake, "a/b", &get("login")).await.unwrap_err();

        assert!(!error.is_retry());
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_an_answer_without_pages_is_rejected() {
        struct Odd(Value);

        impl Caller for Odd {
            async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
                assert_eq!(request.method, Method::GET);
                Ok(self.0.clone())
            }
        }

        for answer in [
            json!({ "pages": 3 }),
            json!({}),
            json!({ "data": [] }),
            json!({ "data": { "pages": null } }),
        ] {
            let error = run(&Odd(answer.clone()), "acme", &get("login"))
                .await
                .unwrap_err();

            assert!(!error.is_retry(), "{answer}");
        }
    }
}
