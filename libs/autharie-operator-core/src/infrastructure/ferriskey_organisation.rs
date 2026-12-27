use reqwest::Method;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{
    IamResult, OrganisationDetail, OrganisationPage, OrganisationRef, OrganisationSummary,
};
use crate::domain::iam::{
    IamError, IamOperation, OrganisationAlias, OrganisationDescription, OrganisationDomain,
    OrganisationName, PageNumber, PageSize, RedirectUrl, SearchTerm, Setting,
};

use crate::infrastructure::ferriskey_agents::{Caller, failure, segment, text};
use crate::infrastructure::ferriskey_clients::next_page;
use crate::infrastructure::ferriskey_webhooks::ApiRequest;

fn into_error(error: AgentsError) -> IamError {
    match error {
        AgentsError::Retry { message } => IamError::Retry { message },
        AgentsError::Rejected { message } => IamError::Rejected { message },
        AgentsError::NotFound => IamError::rejected("the realm or the organisation was not found"),
    }
}

fn malformed() -> IamError {
    IamError::rejected("FerrisKey answered an organisation in a shape the operator does not know")
}

async fn send<C: Caller>(caller: &C, request: ApiRequest) -> Result<Value, IamError> {
    caller
        .call(&request)
        .await
        .map_err(|error| into_error(failure(error)))
}

fn organisations_path(realm: &str) -> Result<String, IamError> {
    Ok(format!(
        "/realms/{}/organizations",
        segment(realm).map_err(into_error)?
    ))
}

fn organisation_path(realm: &str, id: Uuid) -> Result<String, IamError> {
    Ok(format!(
        "{}/{}",
        organisations_path(realm)?,
        id.hyphenated()
    ))
}

fn node(body: &Value) -> &Value {
    if body["data"].is_object() {
        &body["data"]
    } else {
        body
    }
}

fn summary_of(organisation: &Value) -> Option<OrganisationSummary> {
    let field = |key: &str| text(organisation, key).unwrap_or_default().to_string();

    Some(OrganisationSummary {
        id: text(organisation, "id")?.to_string(),
        name: text(organisation, "name")?.to_string(),
        alias: text(organisation, "alias")?.to_string(),
        description: field("description"),
        domain: field("domain"),
        enabled: organisation["enabled"].as_bool().unwrap_or(false),
        redirect_url: field("redirect_url"),
        created_at: field("created_at"),
    })
}

fn detail_of(organisation: &Value) -> Option<OrganisationDetail> {
    Some(OrganisationDetail {
        summary: summary_of(organisation)?,
        updated_at: text(organisation, "updated_at")
            .unwrap_or_default()
            .to_string(),
    })
}

async fn list<C: Caller>(
    caller: &C,
    realm: &str,
    page: PageNumber,
    limit: PageSize,
    search: Option<&SearchTerm>,
) -> Result<OrganisationPage, IamError> {
    let request = ApiRequest::new(Method::GET, organisations_path(realm)?)
        .query("page", page.get())
        .query("limit", limit.get());
    let request = match search {
        Some(term) => request.query("search", term.as_str()),
        None => request,
    };
    let body = send(caller, request).await?;
    let organisations = body["data"].as_array().ok_or_else(malformed)?;

    Ok(OrganisationPage {
        items: organisations
            .iter()
            .map(|organisation| summary_of(organisation).ok_or_else(malformed))
            .collect::<Result<_, _>>()?,
        next_page: next_page(&body),
    })
}

async fn get<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<Value, IamError> {
    let body = send(
        caller,
        ApiRequest::new(Method::GET, organisation_path(realm, id)?),
    )
    .await?;
    let organisation = node(&body);
    text(organisation, "id").ok_or_else(malformed)?;

    Ok(organisation.clone())
}

struct NewOrganisation<'a> {
    name: &'a OrganisationName,
    alias: &'a OrganisationAlias,
    description: Option<&'a OrganisationDescription>,
    domain: Option<&'a OrganisationDomain>,
    enabled: bool,
    redirect_url: Option<&'a RedirectUrl>,
}

async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    new: NewOrganisation<'_>,
) -> Result<OrganisationRef, IamError> {
    let mut post = Map::new();
    post.insert("name".to_string(), json!(new.name.as_str()));
    post.insert("alias".to_string(), json!(new.alias.as_str()));
    post.insert("enabled".to_string(), json!(new.enabled));
    if let Some(description) = new.description {
        post.insert("description".to_string(), json!(description.as_str()));
    }
    if let Some(domain) = new.domain {
        post.insert("domain".to_string(), json!(domain.as_str()));
    }
    if let Some(url) = new.redirect_url {
        post.insert("redirect_url".to_string(), json!(url.as_str()));
    }
    let body = send(
        caller,
        ApiRequest::new(Method::POST, organisations_path(realm)?).body(Value::Object(post)),
    )
    .await?;

    Ok(OrganisationRef {
        id: text(node(&body), "id").ok_or_else(malformed)?.to_string(),
    })
}

struct Changes<'a> {
    name: Option<&'a OrganisationName>,
    alias: Option<&'a OrganisationAlias>,
    description: Option<&'a Setting<OrganisationDescription>>,
    domain: Option<&'a Setting<OrganisationDomain>>,
    enabled: Option<bool>,
    redirect_url: Option<&'a Setting<RedirectUrl>>,
}

fn put_text<T>(
    put: &mut Map<String, Value>,
    key: &str,
    setting: Option<&Setting<T>>,
    as_str: impl Fn(&T) -> &str,
) {
    match setting {
        Some(Setting::Set(value)) => {
            put.insert(key.to_string(), json!(as_str(value)));
        }
        Some(Setting::Clear) => {
            put.insert(key.to_string(), json!(""));
        }
        None => {}
    }
}

async fn update<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
    changes: Changes<'_>,
) -> Result<(), IamError> {
    get(caller, realm, id).await?;

    let mut put = Map::new();
    if let Some(name) = changes.name {
        put.insert("name".to_string(), json!(name.as_str()));
    }
    if let Some(alias) = changes.alias {
        put.insert("alias".to_string(), json!(alias.as_str()));
    }
    put_text(
        &mut put,
        "description",
        changes.description,
        OrganisationDescription::as_str,
    );
    put_text(
        &mut put,
        "domain",
        changes.domain,
        OrganisationDomain::as_str,
    );
    if let Some(enabled) = changes.enabled {
        put.insert("enabled".to_string(), json!(enabled));
    }
    put_text(
        &mut put,
        "redirect_url",
        changes.redirect_url,
        RedirectUrl::as_str,
    );

    send(
        caller,
        ApiRequest::new(Method::PUT, organisation_path(realm, id)?).body(Value::Object(put)),
    )
    .await
    .map(|_| ())
}

async fn delete<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<(), IamError> {
    send(
        caller,
        ApiRequest::new(Method::DELETE, organisation_path(realm, id)?),
    )
    .await
    .map(|_| ())
}

fn reference(id: Uuid) -> IamResult {
    IamResult::OrganisationRef(OrganisationRef {
        id: id.hyphenated().to_string(),
    })
}

pub(super) async fn run<C: Caller>(
    caller: &C,
    realm: &str,
    operation: &IamOperation,
) -> Result<IamResult, IamError> {
    match operation {
        IamOperation::OrganisationsList {
            page,
            limit,
            search,
        } => list(caller, realm, *page, *limit, search.as_ref())
            .await
            .map(IamResult::Organisations),
        IamOperation::OrganisationsGet { id } => {
            let organisation = get(caller, realm, *id).await?;
            detail_of(&organisation)
                .map(|detail| IamResult::Organisation(Box::new(detail)))
                .ok_or_else(malformed)
        }
        IamOperation::OrganisationsCreate {
            name,
            alias,
            description,
            domain,
            enabled,
            redirect_url,
        } => create(
            caller,
            realm,
            NewOrganisation {
                name,
                alias,
                description: description.as_ref(),
                domain: domain.as_ref(),
                enabled: *enabled,
                redirect_url: redirect_url.as_ref(),
            },
        )
        .await
        .map(IamResult::OrganisationRef),
        IamOperation::OrganisationsUpdate {
            id,
            name,
            alias,
            description,
            domain,
            enabled,
            redirect_url,
        } => {
            update(
                caller,
                realm,
                *id,
                Changes {
                    name: name.as_ref(),
                    alias: alias.as_ref(),
                    description: description.as_ref(),
                    domain: domain.as_ref(),
                    enabled: *enabled,
                    redirect_url: redirect_url.as_ref(),
                },
            )
            .await?;
            Ok(reference(*id))
        }
        IamOperation::OrganisationsDelete { id } => {
            delete(caller, realm, *id).await?;
            Ok(reference(*id))
        }
        _ => Err(IamError::rejected("not an organisation operation")),
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::*;
    use crate::infrastructure::ferriskey_webhooks::ApiFailure;

    const ID: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a55";
    const OTHER: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a66";

    type Logged = (Method, String, Vec<(&'static str, String)>, Option<Value>);

    struct Fake {
        log: Mutex<Vec<Logged>>,
        listed: Value,
        organisations: Vec<Value>,
        failure: Option<ApiFailure>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                listed: json!({ "data": [], "metadata": {} }),
                organisations: Vec::new(),
                failure: None,
            }
        }

        fn with_organisation(mut self, organisation: Value) -> Self {
            self.organisations.push(organisation);
            self
        }

        fn listing(mut self, body: Value) -> Self {
            self.listed = body;
            self
        }

        fn failing(mut self, failure: ApiFailure) -> Self {
            self.failure = Some(failure);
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
            if path == "/organizations" && request.method == Method::GET {
                return Ok(self.listed.clone());
            }
            if path == "/organizations" && request.method == Method::POST {
                return Ok(organisation(OTHER));
            }
            let id = path.trim_start_matches("/organizations/");
            match self.organisations.iter().find(|found| found["id"] == id) {
                Some(_) if request.method == Method::DELETE => Ok(Value::Null),
                Some(found) => Ok(found.clone()),
                None => Err(ApiFailure::Rejected {
                    status: 404,
                    message: "not found".to_string(),
                }),
            }
        }
    }

    fn organisation(id: &str) -> Value {
        json!({
            "id": id,
            "realm_id": "realm-1",
            "name": "Acme",
            "alias": "acme",
            "description": "Customer",
            "domain": "acme.com",
            "enabled": true,
            "redirect_url": "https://acme.com/cb",
            "created_at": "2026-10-23T10:00:00Z",
            "updated_at": "2026-10-24T10:00:00Z"
        })
    }

    fn op(body: Value) -> IamOperation {
        IamOperation::from_str(body.to_string().as_str()).unwrap()
    }

    fn out(result: &IamResult) -> Value {
        serde_json::from_slice(&result.to_json().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_a_list_asks_one_page_and_answers_the_summaries() {
        let fake = Fake::new().listing(json!({
            "data": [
                organisation(ID),
                { "id": OTHER, "realm_id": "r", "name": "Bare", "alias": "bare",
                  "description": null, "domain": null, "enabled": false, "redirect_url": null,
                  "created_at": "2026-10-22T10:00:00Z", "updated_at": "2026-10-22T10:00:00Z" }
            ],
            "metadata": { "page": 2, "limit": 10, "next_page": 3 }
        }));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "organisations.list", "page": 2, "limit": 10, "search": " ac " })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("GET".to_string(), "/organizations".to_string())]
        );
        assert_eq!(
            fake.queries()[0],
            [
                ("page", "2".to_string()),
                ("limit", "10".to_string()),
                ("search", "ac".to_string())
            ]
        );
        assert_eq!(
            out(&result),
            json!({
                "items": [
                    {
                        "id": ID, "name": "Acme", "alias": "acme", "description": "Customer",
                        "domain": "acme.com", "enabled": true,
                        "redirect_url": "https://acme.com/cb",
                        "created_at": "2026-10-23T10:00:00Z"
                    },
                    {
                        "id": OTHER, "name": "Bare", "alias": "bare", "description": "",
                        "domain": "", "enabled": false, "redirect_url": "",
                        "created_at": "2026-10-22T10:00:00Z"
                    }
                ],
                "next_page": 3
            })
        );
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_a_list_without_search_takes_the_defaults_and_ends() {
        let fake = Fake::new().listing(json!({ "data": [organisation(ID)], "metadata": {} }));

        let result = run(&fake, "acme", &op(json!({ "type": "organisations.list" })))
            .await
            .unwrap();

        assert_eq!(
            fake.queries()[0],
            [("page", "1".to_string()), ("limit", "25".to_string())]
        );
        assert!(out(&result).get("next_page").is_none());
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_a_get_reads_one_organisation_and_answers_the_detail() {
        let fake = Fake::new().with_organisation(organisation(ID));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "organisations.get", "id": ID })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("GET".to_string(), format!("/organizations/{ID}"))]
        );
        assert_eq!(
            out(&result),
            json!({
                "id": ID, "name": "Acme", "alias": "acme", "description": "Customer",
                "domain": "acme.com", "enabled": true, "redirect_url": "https://acme.com/cb",
                "created_at": "2026-10-23T10:00:00Z", "updated_at": "2026-10-24T10:00:00Z"
            })
        );
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_a_create_posts_the_fields_and_answers_the_id() {
        let fake = Fake::new();

        let full = run(
            &fake,
            "acme",
            &op(json!({
                "type": "organisations.create", "name": "Acme", "alias": "acme",
                "description": "Customer", "domain": "acme.com", "enabled": false,
                "redirect_url": "https://acme.com/cb"
            })),
        )
        .await
        .unwrap();
        let bare = run(
            &fake,
            "acme",
            &op(json!({ "type": "organisations.create", "name": "Bare", "alias": "bare" })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                ("POST".to_string(), "/organizations".to_string()),
                ("POST".to_string(), "/organizations".to_string())
            ]
        );
        assert_eq!(
            fake.bodies(),
            [
                Some(json!({
                    "name": "Acme", "alias": "acme", "description": "Customer",
                    "domain": "acme.com", "enabled": false,
                    "redirect_url": "https://acme.com/cb"
                })),
                Some(json!({ "name": "Bare", "alias": "bare", "enabled": true }))
            ]
        );
        assert_eq!(out(&full), json!({ "id": OTHER }));
        assert_eq!(out(&bare), json!({ "id": OTHER }));
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_an_update_reads_then_puts_and_answers_the_id() {
        let fake = Fake::new().with_organisation(organisation(ID));

        let result = run(
            &fake,
            "acme",
            &op(json!({
                "type": "organisations.update", "id": ID, "name": "New", "alias": "new",
                "description": "Other", "domain": "New.com", "enabled": false,
                "redirect_url": "http://localhost:3000/cb"
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                ("GET".to_string(), format!("/organizations/{ID}")),
                ("PUT".to_string(), format!("/organizations/{ID}"))
            ]
        );
        assert_eq!(
            fake.bodies(),
            [
                None,
                Some(json!({
                    "name": "New", "alias": "new", "description": "Other",
                    "domain": "new.com", "enabled": false,
                    "redirect_url": "http://localhost:3000/cb"
                }))
            ]
        );
        assert_eq!(out(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_organisations_5_a_put_carries_only_what_it_was_asked_to_change() {
        for (body, expected) in [
            (
                json!({ "type": "organisations.update", "id": ID, "enabled": false }),
                json!({ "enabled": false }),
            ),
            (
                json!({ "type": "organisations.update", "id": ID, "name": "New" }),
                json!({ "name": "New" }),
            ),
            (
                json!({ "type": "organisations.update", "id": ID, "domain": "b.com" }),
                json!({ "domain": "b.com" }),
            ),
        ] {
            let fake = Fake::new().with_organisation(organisation(ID));

            run(&fake, "acme", &op(body.clone())).await.unwrap();

            assert_eq!(fake.bodies()[1], Some(expected), "{body}");
            assert_eq!(fake.calls().len(), 2, "{body}");
        }
    }

    #[tokio::test]
    async fn spec_iam_organisations_5_a_null_clears_with_an_empty_string_and_nothing_else() {
        let fake = Fake::new().with_organisation(organisation(ID));

        run(
            &fake,
            "acme",
            &op(json!({
                "type": "organisations.update", "id": ID, "description": null,
                "domain": null, "redirect_url": null
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.bodies()[1],
            Some(json!({ "description": "", "domain": "", "redirect_url": "" }))
        );
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_an_update_of_a_missing_organisation_stops_at_the_read() {
        let fake = Fake::new();

        let error = run(
            &fake,
            "acme",
            &op(json!({ "type": "organisations.update", "id": ID, "name": "New" })),
        )
        .await
        .unwrap_err();

        assert_eq!(
            error,
            IamError::rejected("the realm or the organisation was not found")
        );
        assert_eq!(
            fake.calls(),
            [("GET".to_string(), format!("/organizations/{ID}"))]
        );
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_a_delete_deletes_and_answers_the_id() {
        let fake = Fake::new().with_organisation(organisation(ID));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "organisations.delete", "id": ID })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("DELETE".to_string(), format!("/organizations/{ID}"))]
        );
        assert_eq!(out(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_a_failure_keeps_its_meaning() {
        let body = op(json!({ "type": "organisations.get", "id": ID }));
        let not_found = Fake::new().failing(ApiFailure::Rejected {
            status: 404,
            message: "gone".to_string(),
        });
        let conflict = Fake::new().failing(ApiFailure::Rejected {
            status: 409,
            message: "the alias is taken".to_string(),
        });
        let bad = Fake::new().failing(ApiFailure::Rejected {
            status: 400,
            message: "invalid organisation".to_string(),
        });
        let down = Fake::new().failing(ApiFailure::Retry("FerrisKey is down".to_string()));
        let denied = Fake::new().failing(ApiFailure::Unauthorized);

        assert_eq!(
            run(&not_found, "acme", &body).await.unwrap_err(),
            IamError::rejected("the realm or the organisation was not found")
        );
        assert_eq!(
            run(&conflict, "acme", &body).await.unwrap_err(),
            IamError::rejected("the alias is taken")
        );
        assert_eq!(
            run(&bad, "acme", &body).await.unwrap_err(),
            IamError::rejected("invalid organisation")
        );
        assert!(run(&down, "acme", &body).await.unwrap_err().is_retry());
        assert!(run(&denied, "acme", &body).await.unwrap_err().is_retry());
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_a_realm_that_is_not_a_segment_makes_no_call() {
        let fake = Fake::new();

        let error = run(&fake, "a/b", &op(json!({ "type": "organisations.list" })))
            .await
            .unwrap_err();

        assert!(!error.is_retry());
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn spec_iam_organisations_4_an_answer_in_an_unknown_shape_is_rejected() {
        let fake = Fake::new().with_organisation(json!({ "id": ID }));

        let error = run(
            &fake,
            "acme",
            &op(json!({ "type": "organisations.get", "id": ID })),
        )
        .await
        .unwrap_err();

        assert!(!error.is_retry());
    }
}
