use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{
    Exported, IamResult, TemplateDetail, TemplatePage, TemplateRef, TemplateSummary, Variables,
};
use crate::domain::iam::{
    EmailType, ExportFormat, IamError, IamOperation, PageNumber, PageSize, SearchTerm,
    TemplateBody, TemplateName, TemplateStructure,
};

use crate::infrastructure::ferriskey_agents::{Caller, failure, segment, text};
use crate::infrastructure::ferriskey_clients::next_page;
use crate::infrastructure::ferriskey_webhooks::ApiRequest;

fn into_error(error: AgentsError) -> IamError {
    match error {
        AgentsError::Retry { message } => IamError::Retry { message },
        AgentsError::Rejected { message } => IamError::Rejected { message },
        AgentsError::NotFound => IamError::rejected("the realm or the template was not found"),
    }
}

fn malformed() -> IamError {
    IamError::rejected("FerrisKey answered a template in a shape the operator does not know")
}

async fn send<C: Caller>(caller: &C, request: ApiRequest) -> Result<Value, IamError> {
    caller
        .call(&request)
        .await
        .map_err(|error| into_error(failure(error)))
}

fn templates_path(realm: &str) -> Result<String, IamError> {
    Ok(format!(
        "/realms/{}/email-templates",
        segment(realm).map_err(into_error)?
    ))
}

fn template_path(realm: &str, id: Uuid) -> Result<String, IamError> {
    Ok(format!("{}/{}", templates_path(realm)?, id.hyphenated()))
}

fn node(body: &Value) -> &Value {
    if body["data"].is_object() {
        &body["data"]
    } else {
        body
    }
}

fn summary_of(template: &Value) -> Option<TemplateSummary> {
    Some(TemplateSummary {
        id: text(template, "id")?.to_string(),
        name: text(template, "name")?.to_string(),
        email_type: text(template, "email_type")?.to_string(),
        created_at: text(template, "created_at").unwrap_or_default().to_string(),
        updated_at: text(template, "updated_at").unwrap_or_default().to_string(),
    })
}

fn detail_of(template: &Value) -> Option<TemplateDetail> {
    Some(TemplateDetail {
        summary: summary_of(template)?,
        mjml: text(template, "mjml").unwrap_or_default().to_string(),
        structure: template["structure"].clone(),
    })
}

async fn list<C: Caller>(
    caller: &C,
    realm: &str,
    page: PageNumber,
    limit: PageSize,
    search: Option<&SearchTerm>,
    email_type: Option<EmailType>,
) -> Result<TemplatePage, IamError> {
    let mut request = ApiRequest::new(Method::GET, templates_path(realm)?)
        .query("page", page.get())
        .query("limit", limit.get());
    if let Some(term) = search {
        request = request.query("search", term.as_str());
    }
    if let Some(kind) = email_type {
        request = request.query("email_type", kind.as_str());
    }
    let body = send(caller, request).await?;
    let templates = body["data"].as_array().ok_or_else(malformed)?;

    Ok(TemplatePage {
        items: templates
            .iter()
            .map(|template| summary_of(template).ok_or_else(malformed))
            .collect::<Result<_, _>>()?,
        next_page: next_page(&body),
    })
}

async fn template<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<Value, IamError> {
    let body = send(
        caller,
        ApiRequest::new(Method::GET, template_path(realm, id)?),
    )
    .await?;
    let found = node(&body);
    text(found, "id").ok_or_else(malformed)?;

    Ok(found.clone())
}

async fn variables<C: Caller>(caller: &C, email_type: EmailType) -> Result<Variables, IamError> {
    let body = send(
        caller,
        ApiRequest::new(
            Method::GET,
            format!("/email-templates/variables/{}", email_type.as_str()),
        ),
    )
    .await?;
    let entries = body["data"].as_array().ok_or_else(malformed)?;

    Ok(Variables {
        variables: entries
            .iter()
            .map(|entry| {
                text(entry, "name")
                    .map(ToOwned::to_owned)
                    .ok_or_else(malformed)
            })
            .collect::<Result<_, _>>()?,
    })
}

async fn export<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
    format: ExportFormat,
) -> Result<Exported, IamError> {
    let content = match format {
        ExportFormat::Json => {
            let body = send(
                caller,
                ApiRequest::new(Method::GET, format!("{}/export", template_path(realm, id)?))
                    .query("format", format.as_str()),
            )
            .await?;
            if !body.is_object() {
                return Err(malformed());
            }
            body.to_string()
        }
        ExportFormat::Mjml => text(&template(caller, realm, id).await?, "mjml")
            .ok_or_else(malformed)?
            .to_string(),
    };

    Ok(Exported {
        format: format.as_str().to_string(),
        content,
    })
}

async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    name: &TemplateName,
    email_type: EmailType,
    body: &TemplateBody,
) -> Result<TemplateRef, IamError> {
    let request = match body {
        TemplateBody::Mjml(mjml) => {
            ApiRequest::new(Method::POST, format!("{}/import", templates_path(realm)?)).body(
                json!({
                    "name": name.as_str(),
                    "email_type": email_type.as_str(),
                    "mjml": mjml,
                }),
            )
        }
        TemplateBody::Structure(structure) => ApiRequest::new(Method::POST, templates_path(realm)?)
            .body(json!({
                "name": name.as_str(),
                "email_type": email_type.as_str(),
                "structure": structure,
            })),
    };
    let answer = send(caller, request).await?;

    Ok(TemplateRef {
        id: text(node(&answer), "id").ok_or_else(malformed)?.to_string(),
    })
}

async fn rename<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
    name: &TemplateName,
) -> Result<(), IamError> {
    let current = template(caller, realm, id).await?;
    if !current["structure"].is_object() {
        return Err(malformed());
    }
    send(
        caller,
        ApiRequest::new(Method::PUT, template_path(realm, id)?).body(json!({
            "name": name.as_str(),
            "structure": current["structure"],
        })),
    )
    .await
    .map(|_| ())
}

async fn update<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
    name: Option<&TemplateName>,
    structure: &TemplateStructure,
) -> Result<(), IamError> {
    let name = match name {
        Some(name) => name.as_str().to_string(),
        None => template(caller, realm, id).await?["name"]
            .as_str()
            .ok_or_else(malformed)?
            .to_string(),
    };
    send(
        caller,
        ApiRequest::new(Method::PUT, template_path(realm, id)?).body(json!({
            "name": name,
            "structure": structure.as_value(),
        })),
    )
    .await
    .map(|_| ())
}

async fn delete<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<(), IamError> {
    send(
        caller,
        ApiRequest::new(Method::DELETE, template_path(realm, id)?),
    )
    .await
    .map(|_| ())
}

fn reference(id: Uuid) -> IamResult {
    IamResult::TemplateRef(TemplateRef {
        id: id.hyphenated().to_string(),
    })
}

pub(super) async fn run<C: Caller>(
    caller: &C,
    realm: &str,
    operation: &IamOperation,
) -> Result<IamResult, IamError> {
    match operation {
        IamOperation::EmailTemplatesList {
            page,
            limit,
            search,
            email_type,
        } => list(caller, realm, *page, *limit, search.as_ref(), *email_type)
            .await
            .map(IamResult::Templates),
        IamOperation::EmailTemplatesGet { id } => {
            let found = template(caller, realm, *id).await?;
            detail_of(&found)
                .map(|detail| IamResult::Template(Box::new(detail)))
                .ok_or_else(malformed)
        }
        IamOperation::EmailTemplatesVariables { email_type } => variables(caller, *email_type)
            .await
            .map(IamResult::Variables),
        IamOperation::EmailTemplatesExport { id, format } => export(caller, realm, *id, *format)
            .await
            .map(IamResult::Exported),
        IamOperation::EmailTemplatesCreate {
            name,
            email_type,
            body,
        } => create(caller, realm, name, *email_type, body)
            .await
            .map(IamResult::TemplateRef),
        IamOperation::EmailTemplatesRename { id, name } => {
            rename(caller, realm, *id, name).await?;
            Ok(reference(*id))
        }
        IamOperation::EmailTemplatesUpdate {
            id,
            name,
            structure,
        } => {
            update(caller, realm, *id, name.as_ref(), structure).await?;
            Ok(reference(*id))
        }
        IamOperation::EmailTemplatesDelete { id } => {
            delete(caller, realm, *id).await?;
            Ok(reference(*id))
        }
        _ => Err(IamError::rejected("not an email template operation")),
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
        templates: Vec<Value>,
        exported: Value,
        failure: Option<ApiFailure>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                listed: json!({ "data": [], "metadata": {} }),
                templates: Vec::new(),
                exported: Value::Null,
                failure: None,
            }
        }

        fn with_template(mut self, template: Value) -> Self {
            self.templates.push(template);
            self
        }

        fn listing(mut self, body: Value) -> Self {
            self.listed = body;
            self
        }

        fn exporting(mut self, body: Value) -> Self {
            self.exported = body;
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
            if path.starts_with("/email-templates/variables/") {
                return Ok(json!({ "data": [
                    { "name": "user.email", "description": "The address" },
                    { "name": "link", "description": "The link" }
                ] }));
            }
            if path == "/email-templates" && request.method == Method::GET {
                return Ok(self.listed.clone());
            }
            if (path == "/email-templates" || path == "/email-templates/import")
                && request.method == Method::POST
            {
                return Ok(json!({ "data": template(OTHER, "Created") }));
            }
            if let Some(id) = path
                .strip_prefix("/email-templates/")
                .and_then(|rest| rest.strip_suffix("/export"))
                && self.templates.iter().any(|found| found["id"] == id)
            {
                return Ok(self.exported.clone());
            }
            let id = path.trim_start_matches("/email-templates/");
            match self.templates.iter().find(|found| found["id"] == id) {
                Some(_) if request.method == Method::DELETE => Ok(json!({ "message": "deleted" })),
                Some(found) => Ok(json!({ "data": found })),
                None => Err(ApiFailure::Rejected {
                    status: 404,
                    message: "not found".to_string(),
                }),
            }
        }
    }

    fn template(id: &str, name: &str) -> Value {
        json!({
            "id": id,
            "realm_id": "realm-1",
            "name": name,
            "email_type": "magic_link",
            "structure": { "children": [{ "type": "mj-section", "children": [] }] },
            "mjml": "<mjml><mj-body></mj-body></mjml>",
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
    async fn spec_iam_email_templates_4_a_list_asks_one_page_and_answers_the_summaries() {
        let fake = Fake::new().listing(json!({
            "data": [template(ID, "Welcome"), template(OTHER, "Other")],
            "metadata": { "page": 2, "limit": 10, "next_page": 3 }
        }));

        let result = run(
            &fake,
            "acme",
            &op(json!({
                "type": "email_templates.list", "page": 2, "limit": 10, "search": " wel ",
                "email_type": "magic_link"
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("GET".to_string(), "/email-templates".to_string())]
        );
        assert_eq!(
            fake.queries()[0],
            [
                ("page", "2".to_string()),
                ("limit", "10".to_string()),
                ("search", "wel".to_string()),
                ("email_type", "magic_link".to_string())
            ]
        );
        assert_eq!(
            out(&result),
            json!({
                "items": [
                    {
                        "id": ID, "name": "Welcome", "email_type": "magic_link",
                        "created_at": "2026-10-23T10:00:00Z", "updated_at": "2026-10-24T10:00:00Z"
                    },
                    {
                        "id": OTHER, "name": "Other", "email_type": "magic_link",
                        "created_at": "2026-10-23T10:00:00Z", "updated_at": "2026-10-24T10:00:00Z"
                    }
                ],
                "next_page": 3
            })
        );
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_a_list_without_filters_sends_only_the_page_and_the_limit() {
        let fake = Fake::new();

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.list" })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.queries()[0],
            [("page", "1".to_string()), ("limit", "25".to_string())]
        );
        assert_eq!(out(&result), json!({ "items": [] }));
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_a_get_reads_one_template_and_answers_the_detail() {
        let fake = Fake::new().with_template(template(ID, "Welcome"));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.get", "id": ID })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("GET".to_string(), format!("/email-templates/{ID}"))]
        );
        assert_eq!(
            out(&result),
            json!({
                "id": ID, "name": "Welcome", "email_type": "magic_link",
                "created_at": "2026-10-23T10:00:00Z", "updated_at": "2026-10-24T10:00:00Z",
                "mjml": "<mjml><mj-body></mj-body></mjml>",
                "structure": { "children": [{ "type": "mj-section", "children": [] }] }
            })
        );
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_the_variables_path_has_no_realm_prefix() {
        let fake = Fake::new();

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.variables", "email_type": "reset_password" })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.log.lock().unwrap()[0].1,
            "/email-templates/variables/reset_password"
        );
        assert_eq!(out(&result), json!({ "variables": ["user.email", "link"] }));
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_a_json_export_asks_the_export_and_answers_its_text() {
        let envelope = json!({
            "ferriskey": "email-template", "version": 1, "name": "Welcome",
            "email_type": "magic_link", "tree": []
        });
        let fake = Fake::new()
            .with_template(template(ID, "Welcome"))
            .exporting(envelope.clone());

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.export", "id": ID, "format": "json" })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("GET".to_string(), format!("/email-templates/{ID}/export"))]
        );
        assert_eq!(fake.queries()[0], [("format", "json".to_string())]);
        let answer = out(&result);
        assert_eq!(answer["format"], "json");
        assert_eq!(
            serde_json::from_str::<Value>(answer["content"].as_str().unwrap()).unwrap(),
            envelope
        );
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_an_mjml_export_answers_the_markup_of_the_template() {
        let fake = Fake::new().with_template(template(ID, "Welcome"));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.export", "id": ID, "format": "mjml" })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("GET".to_string(), format!("/email-templates/{ID}"))]
        );
        assert_eq!(
            out(&result),
            json!({ "format": "mjml", "content": "<mjml><mj-body></mj-body></mjml>" })
        );
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_an_export_in_an_unknown_shape_is_rejected() {
        let json_export = Fake::new().with_template(template(ID, "Welcome"));
        let mut no_mjml = template(ID, "Welcome");
        no_mjml["mjml"] = Value::Null;
        let missing = Fake::new().with_template(no_mjml);

        for (fake, format) in [(&json_export, "json"), (&missing, "mjml")] {
            let error = run(
                fake,
                "acme",
                &op(json!({ "type": "email_templates.export", "id": ID, "format": format })),
            )
            .await
            .unwrap_err();

            assert!(!error.is_retry());
        }
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_a_create_from_mjml_posts_the_import() {
        let fake = Fake::new();

        let result = run(
            &fake,
            "acme",
            &op(json!({
                "type": "email_templates.create", "name": " Welcome ",
                "email_type": "email_verification", "mjml": "<mjml/>"
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("POST".to_string(), "/email-templates/import".to_string())]
        );
        assert_eq!(
            fake.bodies(),
            [Some(json!({
                "name": "Welcome", "email_type": "email_verification", "mjml": "<mjml/>"
            }))]
        );
        assert_eq!(out(&result), json!({ "id": OTHER }));
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_a_create_from_a_structure_posts_the_template() {
        let fake = Fake::new();

        let result = run(
            &fake,
            "acme",
            &op(json!({
                "type": "email_templates.create", "name": "Welcome",
                "email_type": "reset_password", "structure": { "children": [] }
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("POST".to_string(), "/email-templates".to_string())]
        );
        assert_eq!(
            fake.bodies(),
            [Some(json!({
                "name": "Welcome", "email_type": "reset_password",
                "structure": { "children": [] }
            }))]
        );
        assert_eq!(out(&result), json!({ "id": OTHER }));
    }

    #[tokio::test]
    async fn spec_iam_email_templates_5_a_rename_is_one_get_and_one_put_with_the_same_structure() {
        let fake = Fake::new().with_template(template(ID, "Welcome"));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.rename", "id": ID, "name": " New " })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                ("GET".to_string(), format!("/email-templates/{ID}")),
                ("PUT".to_string(), format!("/email-templates/{ID}"))
            ]
        );
        assert_eq!(
            fake.bodies(),
            [
                None,
                Some(json!({
                    "name": "New",
                    "structure": { "children": [{ "type": "mj-section", "children": [] }] }
                }))
            ]
        );
        assert_eq!(out(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_email_templates_5_a_rename_without_a_structure_makes_no_put() {
        let mut bare = template(ID, "Welcome");
        bare["structure"] = Value::Null;
        let fake = Fake::new().with_template(bare);

        let error = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.rename", "id": ID, "name": "New" })),
        )
        .await
        .unwrap_err();

        assert!(!error.is_retry());
        assert_eq!(fake.calls().len(), 1);
    }

    #[tokio::test]
    async fn spec_iam_email_templates_update_a_named_update_is_one_put_with_the_name_and_the_structure()
     {
        let fake = Fake::new().with_template(template(ID, "Welcome"));

        let result = run(
            &fake,
            "acme",
            &op(json!({
                "type": "email_templates.update", "id": ID, "name": " New ",
                "structure": { "children": [] }
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("PUT".to_string(), format!("/email-templates/{ID}"))]
        );
        assert_eq!(
            fake.bodies(),
            [Some(
                json!({ "name": "New", "structure": { "children": [] } })
            )]
        );
        assert_eq!(out(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_email_templates_update_an_unnamed_update_reads_the_name_then_puts_it() {
        let fake = Fake::new().with_template(template(ID, "Welcome"));

        let result = run(
            &fake,
            "acme",
            &op(json!({
                "type": "email_templates.update", "id": ID,
                "structure": { "children": [{ "type": "mj-text" }] }
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                ("GET".to_string(), format!("/email-templates/{ID}")),
                ("PUT".to_string(), format!("/email-templates/{ID}"))
            ]
        );
        assert_eq!(
            fake.bodies(),
            [
                None,
                Some(json!({
                    "name": "Welcome",
                    "structure": { "children": [{ "type": "mj-text" }] }
                }))
            ]
        );
        assert_eq!(out(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_email_templates_update_a_current_template_without_a_name_is_malformed() {
        let mut nameless = template(ID, "Welcome");
        nameless["name"] = json!(7);
        let fake = Fake::new().with_template(nameless);

        let error = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.update", "id": ID, "structure": {} })),
        )
        .await
        .unwrap_err();

        assert_eq!(error, malformed());
        assert_eq!(fake.calls().len(), 1);
    }

    #[tokio::test]
    async fn spec_iam_email_templates_update_failures_keep_their_meaning() {
        let named = op(json!({
            "type": "email_templates.update", "id": ID, "name": "New", "structure": {}
        }));
        let unnamed = op(json!({ "type": "email_templates.update", "id": ID, "structure": {} }));
        let bad = Fake::new().failing(ApiFailure::Rejected {
            status: 400,
            message: "invalid structure".to_string(),
        });
        let down = Fake::new().failing(ApiFailure::Retry("FerrisKey is down".to_string()));
        let missing = Fake::new();

        assert_eq!(
            run(&bad, "acme", &named).await.unwrap_err(),
            IamError::rejected("invalid structure")
        );
        assert_eq!(
            run(&missing, "acme", &named).await.unwrap_err(),
            IamError::rejected("the realm or the template was not found")
        );
        assert_eq!(
            run(&missing, "acme", &unnamed).await.unwrap_err(),
            IamError::rejected("the realm or the template was not found")
        );
        assert!(run(&down, "acme", &named).await.unwrap_err().is_retry());
        assert!(run(&down, "acme", &unnamed).await.unwrap_err().is_retry());
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_a_delete_is_one_delete_and_answers_the_id() {
        let fake = Fake::new().with_template(template(ID, "Welcome"));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "email_templates.delete", "id": ID })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [("DELETE".to_string(), format!("/email-templates/{ID}"))]
        );
        assert_eq!(out(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_a_failure_keeps_its_meaning() {
        let body = op(json!({ "type": "email_templates.get", "id": ID }));
        let not_found = Fake::new().failing(ApiFailure::Rejected {
            status: 404,
            message: "gone".to_string(),
        });
        let conflict = Fake::new().failing(ApiFailure::Rejected {
            status: 409,
            message: "the name is taken".to_string(),
        });
        let bad = Fake::new().failing(ApiFailure::Rejected {
            status: 400,
            message: "invalid mjml".to_string(),
        });
        let down = Fake::new().failing(ApiFailure::Retry("FerrisKey is down".to_string()));
        let denied = Fake::new().failing(ApiFailure::Unauthorized);

        assert_eq!(
            run(&not_found, "acme", &body).await.unwrap_err(),
            IamError::rejected("the realm or the template was not found")
        );
        assert_eq!(
            run(&conflict, "acme", &body).await.unwrap_err(),
            IamError::rejected("the name is taken")
        );
        assert_eq!(
            run(&bad, "acme", &body).await.unwrap_err(),
            IamError::rejected("invalid mjml")
        );
        assert!(run(&down, "acme", &body).await.unwrap_err().is_retry());
        assert!(run(&denied, "acme", &body).await.unwrap_err().is_retry());
    }

    #[tokio::test]
    async fn spec_iam_email_templates_4_a_realm_that_is_not_a_segment_makes_no_call() {
        let fake = Fake::new();

        let error = run(&fake, "a/b", &op(json!({ "type": "email_templates.list" })))
            .await
            .unwrap_err();

        assert!(!error.is_retry());
        assert!(fake.calls().is_empty());
    }
}
