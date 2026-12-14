use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{IamResult, PageDetail, PageEntry, PageList, PageRef};
use crate::domain::iam::{IamError, IamOperation, PageTree, PortalPageType};

use crate::infrastructure::ferriskey_agents::{Caller, failure, segment};
use crate::infrastructure::ferriskey_webhooks::ApiRequest;

fn into_error(error: AgentsError) -> IamError {
    match error {
        AgentsError::Retry { message } => IamError::Retry { message },
        AgentsError::Rejected { message } => IamError::Rejected { message },
        AgentsError::NotFound => IamError::rejected("the realm or the portal theme was not found"),
    }
}

fn malformed() -> IamError {
    IamError::rejected("FerrisKey answered a portal theme in a shape the operator does not know")
}

async fn send<C: Caller>(caller: &C, request: ApiRequest) -> Result<Value, IamError> {
    caller
        .call(&request)
        .await
        .map_err(|error| into_error(failure(error)))
}

fn portal_path(realm: &str) -> Result<String, IamError> {
    Ok(format!(
        "/realms/{}/portal",
        segment(realm).map_err(into_error)?
    ))
}

fn node(body: &Value) -> &Value {
    if body["data"].is_object() {
        &body["data"]
    } else {
        body
    }
}

fn theme_id_of(id: &str) -> Result<Uuid, IamError> {
    Uuid::parse_str(id).map_err(|_| malformed())
}

async fn first_theme<C: Caller>(caller: &C, realm: &str) -> Result<Uuid, IamError> {
    let theme_path = format!("{}/theme", portal_path(realm)?);
    let stored = send(caller, ApiRequest::new(Method::GET, theme_path.clone())).await?;
    let tokens = node(&stored);
    if !tokens.is_object() {
        return Err(malformed());
    }
    let created = send(
        caller,
        ApiRequest::new(Method::PUT, theme_path).body(json!({ "config": tokens })),
    )
    .await?;

    theme_id_of(node(&created)["id"].as_str().ok_or_else(malformed)?)
}

struct Active {
    theme_id: Option<Uuid>,
    tree: Value,
}

async fn active<C: Caller>(
    caller: &C,
    realm: &str,
    page_type: PortalPageType,
) -> Result<Active, IamError> {
    let body = send(
        caller,
        ApiRequest::new(Method::GET, format!("{}/active", portal_path(realm)?))
            .query("page_type", page_type.as_str()),
    )
    .await?;
    let found = node(&body);
    let theme_id = match found.get("theme_id") {
        Some(Value::Null) => None,
        Some(Value::String(id)) => Some(theme_id_of(id)?),
        _ => return Err(malformed()),
    };

    Ok(Active {
        theme_id,
        tree: if found["page_tree"].is_array() {
            found["page_tree"].clone()
        } else {
            json!([])
        },
    })
}

async fn get<C: Caller>(
    caller: &C,
    realm: &str,
    page_type: PortalPageType,
) -> Result<PageDetail, IamError> {
    Ok(PageDetail {
        page_type: page_type.as_str().to_string(),
        tree: active(caller, realm, page_type).await?.tree,
    })
}

async fn list<C: Caller>(caller: &C, realm: &str) -> Result<PageList, IamError> {
    let theme_id = active(caller, realm, PortalPageType::Login).await?.theme_id;
    let theme = match theme_id {
        Some(id) => {
            let body = send(
                caller,
                ApiRequest::new(
                    Method::GET,
                    format!("{}/themes/{}", portal_path(realm)?, id.hyphenated()),
                ),
            )
            .await?;
            let found = node(&body);
            if !found["pages"].is_object() {
                return Err(malformed());
            }
            Some(found["pages"].clone())
        }
        None => None,
    };

    Ok(PageList {
        items: PortalPageType::ALL
            .into_iter()
            .map(|page_type| PageEntry {
                page_type: page_type.as_str().to_string(),
                customised: theme.as_ref().is_some_and(|pages| {
                    pages[page_type.theme_key()]
                        .as_array()
                        .is_some_and(|tree| !tree.is_empty())
                }),
            })
            .collect(),
    })
}

async fn put<C: Caller>(
    caller: &C,
    realm: &str,
    page_type: PortalPageType,
    tree: &PageTree,
) -> Result<(), IamError> {
    let theme_id = match active(caller, realm, page_type).await?.theme_id {
        Some(id) => id,
        None => first_theme(caller, realm).await?,
    };
    send(
        caller,
        ApiRequest::new(
            Method::PUT,
            format!(
                "{}/themes/{}/pages/{}",
                portal_path(realm)?,
                theme_id.hyphenated(),
                page_type.as_str()
            ),
        )
        .body(json!({ "tree": tree.as_value() })),
    )
    .await
    .map(|_| ())
}

pub(super) async fn run<C: Caller>(
    caller: &C,
    realm: &str,
    operation: &IamOperation,
) -> Result<IamResult, IamError> {
    match operation {
        IamOperation::PortalPagesList => list(caller, realm).await.map(IamResult::Pages),
        IamOperation::PortalPagesGet { page_type } => get(caller, realm, *page_type)
            .await
            .map(|detail| IamResult::Page(Box::new(detail))),
        IamOperation::PortalPagesPut { page_type, tree } => {
            put(caller, realm, *page_type, tree).await?;
            Ok(IamResult::PageRef(PageRef {
                page_type: page_type.as_str().to_string(),
            }))
        }
        _ => Err(IamError::rejected("not a portal page operation")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::*;
    use crate::infrastructure::ferriskey_webhooks::ApiFailure;

    const THEME: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a55";

    type Logged = (Method, String, Vec<(&'static str, String)>, Option<Value>);

    struct Fake {
        log: Mutex<Vec<Logged>>,
        theme: Mutex<Option<&'static str>>,
        pages: Value,
        tokens: Value,
        wrapped: bool,
        failure: Option<ApiFailure>,
        failing_put: Option<ApiFailure>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                theme: Mutex::new(None),
                pages: json!({}),
                tokens: json!({ "colors": { "primaryButton": "#112233" } }),
                wrapped: false,
                failure: None,
                failing_put: None,
            }
        }

        fn with_theme(self, pages: Value) -> Self {
            *self.theme.lock().unwrap() = Some(THEME);
            Self { pages, ..self }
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
                .map(|(method, path, _, _)| {
                    (
                        method.to_string(),
                        path.trim_start_matches("/realms/acme").to_string(),
                    )
                })
                .collect()
        }

        fn queries(&self) -> Vec<Vec<(&'static str, String)>> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|call| call.2.clone())
                .collect()
        }

        fn bodies(&self) -> Vec<Option<Value>> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|call| call.3.clone())
                .collect()
        }
    }

    impl Caller for Fake {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            self.log.lock().unwrap().push((
                request.method.clone(),
                request.path.clone(),
                request.query.clone(),
                request.body.clone(),
            ));
            if let Some(failure) = &self.failure {
                return Err(failure.clone());
            }
            let path = request.path.trim_start_matches("/realms/acme");
            let theme = *self.theme.lock().unwrap();
            if path == "/portal/active" {
                let asked = request
                    .query
                    .iter()
                    .find(|(key, _)| *key == "page_type")
                    .map(|(_, value)| value.as_str())
                    .unwrap_or_default();
                let key = PortalPageType::ALL
                    .into_iter()
                    .find(|page| page.as_str() == asked)
                    .map(PortalPageType::theme_key)
                    .unwrap_or_default();
                let tree = if theme.is_some() && self.pages[key].is_array() {
                    self.pages[key].clone()
                } else if theme.is_some() {
                    Value::Null
                } else {
                    json!([])
                };
                let answer = json!({
                    "theme_id": theme, "design_tokens": {}, "layout_id": null,
                    "page_tree": tree
                });
                return Ok(if self.wrapped {
                    json!({ "data": answer })
                } else {
                    answer
                });
            }
            if path == "/portal/theme" && request.method == Method::GET {
                return Ok(json!({ "data": self.tokens }));
            }
            if path == "/portal/theme" && request.method == Method::PUT {
                *self.theme.lock().unwrap() = Some(THEME);
                return Ok(json!({ "data": { "id": THEME } }));
            }
            if path == format!("/portal/themes/{THEME}") && request.method == Method::GET {
                return Ok(json!({ "data": { "id": THEME, "pages": self.pages } }));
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
        IamOperation::try_from(body.to_string().as_str()).unwrap()
    }

    fn out(result: &IamResult) -> Value {
        serde_json::from_slice(&result.to_json().unwrap()).unwrap()
    }

    fn pair(method: &str, path: &str) -> (String, String) {
        (method.to_string(), path.to_string())
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_get_answers_the_tree_of_the_active_theme() {
        let tree = json!([{ "type": "box", "children": [] }]);
        let fake = Fake::new().with_theme(json!({ "forgotPassword": tree }));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "portal_pages.get", "page_type": "forgot_password" })),
        )
        .await
        .unwrap();

        assert_eq!(fake.calls(), [pair("GET", "/portal/active")]);
        assert_eq!(
            fake.queries()[0],
            [("page_type", "forgot_password".to_string())]
        );
        assert_eq!(
            out(&result),
            json!({ "page_type": "forgot_password", "tree": tree })
        );
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_get_answers_an_empty_array_when_there_is_no_tree() {
        let body = op(json!({ "type": "portal_pages.get", "page_type": "login" }));
        let null_tree = Fake::new().with_theme(json!({ "login": null }));
        let no_theme = Fake::new();

        for fake in [&null_tree, &no_theme] {
            assert_eq!(
                out(&run(fake, "acme", &body).await.unwrap()),
                json!({ "page_type": "login", "tree": [] })
            );
        }
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_get_reads_an_answer_wrapped_in_data() {
        let tree = json!([{ "type": "box" }]);
        let fake = Fake::new().with_theme(json!({ "login": tree })).wrapping();

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "portal_pages.get", "page_type": "login" })),
        )
        .await
        .unwrap();

        assert_eq!(out(&result)["tree"], tree);
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_list_without_an_active_theme_makes_one_call() {
        let fake = Fake::new();

        let result = run(&fake, "acme", &op(json!({ "type": "portal_pages.list" })))
            .await
            .unwrap();

        assert_eq!(fake.calls(), [pair("GET", "/portal/active")]);
        assert_eq!(fake.queries()[0], [("page_type", "login".to_string())]);
        let answer = out(&result);
        let items = answer["items"].as_array().unwrap();
        assert_eq!(items.len(), 14);
        for (item, page) in items.iter().zip(PortalPageType::ALL) {
            assert_eq!(
                item,
                &json!({ "page_type": page.as_str(), "customised": false })
            );
        }
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_list_reads_the_camel_case_pages_of_the_theme() {
        let fake = Fake::new().with_theme(json!({
            "login": [{ "type": "box" }],
            "register": [],
            "forgotPassword": [{ "type": "box" }],
            "magicLinkRequest": [{ "type": "box" }],
            "totpSetup": null,
            "accountChooser": {},
            "forgot_password": [{ "type": "wrong" }]
        }));

        let result = run(&fake, "acme", &op(json!({ "type": "portal_pages.list" })))
            .await
            .unwrap();

        assert_eq!(
            fake.calls(),
            [
                pair("GET", "/portal/active"),
                pair("GET", &format!("/portal/themes/{THEME}"))
            ]
        );
        let customised = out(&result)["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["customised"] == true)
            .map(|item| item["page_type"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            customised,
            ["login", "forgot_password", "magic_link_request"]
        );
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_5_a_put_on_a_realm_with_a_theme_never_puts_the_theme() {
        let tree = json!([{ "type": "box", "children": [] }]);
        let fake = Fake::new().with_theme(json!({}));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "portal_pages.put", "page_type": "totp_setup", "tree": tree })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                pair("GET", "/portal/active"),
                pair("PUT", &format!("/portal/themes/{THEME}/pages/totp_setup"))
            ]
        );
        assert_eq!(fake.bodies(), [None, Some(json!({ "tree": tree }))]);
        assert_eq!(out(&result), json!({ "page_type": "totp_setup" }));
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_5_a_put_on_a_realm_without_a_theme_creates_one_first() {
        let tree = json!([{ "type": "box" }]);
        let fake = Fake::new();

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "portal_pages.put", "page_type": "login", "tree": tree })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                pair("GET", "/portal/active"),
                pair("GET", "/portal/theme"),
                pair("PUT", "/portal/theme"),
                pair("PUT", &format!("/portal/themes/{THEME}/pages/login"))
            ]
        );
        assert_eq!(
            fake.bodies(),
            [
                None,
                None,
                Some(json!({ "config": { "colors": { "primaryButton": "#112233" } } })),
                Some(json!({ "tree": tree }))
            ]
        );
        assert_eq!(out(&result), json!({ "page_type": "login" }));
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_a_ferriskey_refusal_comes_back_with_its_message() {
        let body = op(json!({ "type": "portal_pages.put", "page_type": "login", "tree": [] }));
        let unprocessable =
            Fake::new()
                .with_theme(json!({}))
                .failing_page_put(ApiFailure::Rejected {
                    status: 422,
                    message: "the page needs a submit button".to_string(),
                });
        let bad = Fake::new()
            .with_theme(json!({}))
            .failing_page_put(ApiFailure::Rejected {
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
        let body = op(json!({ "type": "portal_pages.get", "page_type": "login" }));
        let not_found = Fake::new().failing(ApiFailure::Rejected {
            status: 404,
            message: "gone".to_string(),
        });
        let down = Fake::new().failing(ApiFailure::Retry("FerrisKey is down".to_string()));
        let denied = Fake::new().failing(ApiFailure::Unauthorized);

        assert_eq!(
            run(&not_found, "acme", &body).await.unwrap_err(),
            IamError::rejected("the realm or the portal theme was not found")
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
        let fake = Fake::new();

        let error = run(&fake, "a/b", &op(json!({ "type": "portal_pages.list" })))
            .await
            .unwrap_err();

        assert!(!error.is_retry());
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn spec_iam_portal_pages_4_an_answer_without_a_theme_id_is_rejected() {
        struct Odd(Value);

        impl Caller for Odd {
            async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
                assert_eq!(request.method, Method::GET);
                Ok(self.0.clone())
            }
        }

        for answer in [
            json!({ "theme_id": 3 }),
            json!({}),
            json!({ "data": [] }),
            json!({ "theme": { "theme_id": null } }),
        ] {
            let error = run(
                &Odd(answer.clone()),
                "acme",
                &op(json!({ "type": "portal_pages.put", "page_type": "login", "tree": [] })),
            )
            .await
            .unwrap_err();

            assert!(!error.is_retry(), "{answer}");
        }
    }
}
