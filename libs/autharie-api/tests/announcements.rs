use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::{
        announcements::{
            list_announcements::list_announcements_handler,
            mark_seen::mark_announcements_seen_handler, unread::count_unread_announcements_handler,
        },
        platform::announcements::{
            create_announcement_handler, delete_announcement_handler,
            list_platform_announcements_handler, publish_announcement_handler,
            update_announcement_handler,
        },
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::AutharieService;
use axum::{
    Extension, Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use axum_extra::routing::RouterExt;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

const SERIAL_LOCK: i64 = 7_207_120_701;

async fn serial() -> PgConnection {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL was checked by pool()");
    let mut connection = PgConnection::connect(&url).await.expect("a connection");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(SERIAL_LOCK)
        .execute(&mut connection)
        .await
        .expect("the lock");

    connection
}

async fn pool() -> Option<PgPool> {
    let url = std::env::var("DATABASE_URL")
        .ok()
        .filter(|url| !url.is_empty());

    let Some(url) = url else {
        assert!(
            std::env::var("REQUIRE_DATABASE_URL").is_err(),
            "REQUIRE_DATABASE_URL is set but DATABASE_URL is not"
        );
        eprintln!("skipped: DATABASE_URL is not set");
        return None;
    };

    Some(
        PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect(&url)
            .await
            .expect("DATABASE_URL is set but the database is unreachable"),
    )
}

struct Person {
    id: Uuid,
    operator: bool,
}

impl Person {
    async fn seed(pool: &PgPool, operator: bool) -> Self {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'announcements', $3)",
        )
        .bind(id)
        .bind(format!("{id}@announcements-api.test"))
        .bind(id.to_string())
        .execute(pool)
        .await
        .expect("a user");

        Self { id, operator }
    }

    fn identity(&self) -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: self.id.to_string(),
            username: "announcements".to_string(),
            email: None,
            name: None,
            roles: if self.operator {
                vec!["autharie-operator".to_string()]
            } else {
                vec![]
            },
        })
    }

    async fn app(&self, pool: &PgPool) -> Client {
        Client(
            Router::new()
                .typed_get(list_announcements_handler)
                .typed_get(count_unread_announcements_handler)
                .typed_put(mark_announcements_seen_handler)
                .typed_get(list_platform_announcements_handler)
                .typed_post(create_announcement_handler)
                .typed_patch(update_announcement_handler)
                .typed_put(publish_announcement_handler)
                .typed_delete(delete_announcement_handler)
                .layer(Extension(self.identity()))
                .with_state(AppState {
                    args: Arc::new(Args::default()),
                    service: AutharieService::new(pool.clone()),
                    certificate_source: None,
                    quickwit_search: None,
                    quickwit_traces: None,
                    billing: None,
                    support: None,
                    dataplane_releases: None,
                }),
        )
    }
}

struct Client(Router);

impl Client {
    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(match body {
                Some(body) => Body::from(body.to_string()),
                None => Body::empty(),
            })
            .expect("a request");

        let response = self.0.clone().oneshot(request).await.expect("a response");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");

        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn create(&self, title: &str, body: &str) -> Value {
        let (status, created) = self
            .call(
                Method::POST,
                "/platform/announcements",
                Some(json!({ "title": title, "body": body })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        created["data"].clone()
    }

    async fn publish(&self, id: &Value) -> Value {
        let (status, published) = self
            .call(
                Method::PUT,
                &format!("/platform/announcements/{}/status", id.as_str().unwrap()),
                Some(json!({ "status": "published" })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{published}");

        published["data"].clone()
    }

    async fn unread(&self) -> u64 {
        let (status, unread) = self.call(Method::GET, "/announcements/unread", None).await;
        assert_eq!(status, StatusCode::OK, "{unread}");

        unread["data"]["count"].as_u64().expect("a count")
    }
}

async fn forget(pool: &PgPool, announcements: &[&Value], people: &[&Person]) {
    for announcement in announcements {
        sqlx::query("DELETE FROM announcements WHERE id = $1")
            .bind(Uuid::parse_str(announcement["id"].as_str().unwrap()).unwrap())
            .execute(pool)
            .await
            .expect("cleanup");
    }
    for person in people {
        sqlx::query("DELETE FROM fleet_audit_log WHERE actor_subject = $1")
            .bind(person.id.to_string())
            .execute(pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(person.id)
            .execute(pool)
            .await
            .expect("cleanup");
    }
}

#[tokio::test]
async fn a1_a_user_lists_the_published_and_never_a_draft() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let user = Person::seed(&pool, false).await;
    let (staff_api, user_api) = (staff.app(&pool).await, user.app(&pool).await);
    let live = staff_api.create("a1 live", "visible").await;
    let live = staff_api.publish(&live["id"]).await;
    let hidden = staff_api.create("a1 hidden", "not yet").await;

    let (status, listed) = user_api
        .call(Method::GET, "/announcements?limit=50", None)
        .await;
    let (_, staff_listed) = staff_api
        .call(Method::GET, "/platform/announcements?limit=50", None)
        .await;
    forget(&pool, &[&live, &hidden], &[&staff, &user]).await;

    assert_eq!(status, StatusCode::OK, "{listed}");
    let ids: Vec<_> = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].clone())
        .collect();
    assert!(ids.contains(&live["id"]));
    assert!(!ids.contains(&hidden["id"]));
    assert!(
        listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["status"] == "published")
    );
    let staff_ids: Vec<_> = staff_listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].clone())
        .collect();
    assert!(staff_ids.contains(&live["id"]) && staff_ids.contains(&hidden["id"]));
}

#[tokio::test]
async fn a2_publishing_raises_unread_seen_clears_it_and_an_edit_keeps_it_clear() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let user = Person::seed(&pool, false).await;
    let (staff_api, user_api) = (staff.app(&pool).await, user.app(&pool).await);
    let before = user_api.unread().await;

    let draft = staff_api.create("a2", "news").await;
    let while_draft = user_api.unread().await;
    let live = staff_api.publish(&draft["id"]).await;
    let after_publish = user_api.unread().await;

    let (seen, _) = user_api
        .call(Method::PUT, "/announcements/seen", None)
        .await;
    let after_seen = user_api.unread().await;

    let (edited, _) = staff_api
        .call(
            Method::PATCH,
            &format!("/platform/announcements/{}", live["id"].as_str().unwrap()),
            Some(json!({ "body": "news, corrected" })),
        )
        .await;
    let after_edit = user_api.unread().await;
    forget(&pool, &[&live], &[&staff, &user]).await;

    assert_eq!(before, 0);
    assert_eq!(while_draft, 0);
    assert_eq!(after_publish, 1);
    assert_eq!(seen, StatusCode::NO_CONTENT);
    assert_eq!(after_seen, 0);
    assert_eq!(edited, StatusCode::OK);
    assert_eq!(after_edit, 0);
}

#[tokio::test]
async fn a3_a_user_created_after_the_publication_has_nothing_unread() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let staff_api = staff.app(&pool).await;
    let live = staff_api.create("a3", "old news").await;
    let live = staff_api.publish(&live["id"]).await;
    tokio::time::sleep(Duration::from_millis(20)).await;

    let newcomer = Person::seed(&pool, false).await;
    let unread = newcomer.app(&pool).await.unread().await;
    forget(&pool, &[&live], &[&staff, &newcomer]).await;

    assert_eq!(unread, 0);
}

#[tokio::test]
async fn a4_every_write_and_the_staff_list_refuse_a_caller_without_the_operator_role() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let nobody = Person::seed(&pool, false).await;
    let (staff_api, nobody_api) = (staff.app(&pool).await, nobody.app(&pool).await);
    let existing = staff_api.create("a4", "body").await;
    let uri = format!(
        "/platform/announcements/{}",
        existing["id"].as_str().unwrap()
    );

    let cases = [
        (Method::GET, "/platform/announcements".to_string(), None),
        (
            Method::POST,
            "/platform/announcements".to_string(),
            Some(json!({ "title": "t", "body": "b" })),
        ),
        (Method::PATCH, uri.clone(), Some(json!({ "title": "x" }))),
        (
            Method::PUT,
            format!("{uri}/status"),
            Some(json!({ "status": "published" })),
        ),
        (Method::DELETE, uri.clone(), None),
    ];
    let mut statuses = Vec::new();
    for (method, uri, body) in cases {
        let (status, error) = nobody_api.call(method.clone(), &uri, body).await;
        statuses.push((method, status, error["message"].to_string()));
    }

    let (_, after) = staff_api.call(Method::GET, &uri, None).await;
    let (_, listed) = staff_api
        .call(Method::GET, "/platform/announcements?limit=50", None)
        .await;
    forget(&pool, &[&existing], &[&staff, &nobody]).await;

    for (method, status, message) in statuses {
        assert_eq!(status, StatusCode::FORBIDDEN, "{method}");
        assert!(message.contains("operate_fleet") || message.contains("view_estate"));
    }
    assert_eq!(after, Value::Null);
    let item = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == existing["id"])
        .expect("still there");
    assert_eq!(item["title"], "a4");
    assert_eq!(item["status"], "draft");
}

#[tokio::test]
async fn a5_a_value_outside_its_bounds_answers_400_naming_the_field_and_stores_nothing() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let existing = api.create("a5 fine", "body").await;
    let uri = format!(
        "/platform/announcements/{}",
        existing["id"].as_str().unwrap()
    );

    let creations = [
        ("title", json!({ "title": "  ", "body": "b" })),
        ("title", json!({ "title": "t".repeat(121), "body": "b" })),
        ("body", json!({ "title": "t", "body": "" })),
        ("body", json!({ "title": "t", "body": "b".repeat(2001) })),
        (
            "link",
            json!({ "title": "t", "body": "b", "link": "http://insecure.test" }),
        ),
        (
            "link",
            json!({ "title": "t", "body": "b", "link": "not a url" }),
        ),
    ];
    let mut refusals = Vec::new();
    for (field, body) in creations {
        let (status, error) = api
            .call(Method::POST, "/platform/announcements", Some(body))
            .await;
        refusals.push((
            field,
            status,
            error["message"].as_str().unwrap_or("").to_string(),
        ));
    }
    let (patch_status, patch_error) = api
        .call(
            Method::PATCH,
            &uri,
            Some(json!({ "title": "ok", "body": "b".repeat(2001) })),
        )
        .await;
    let (limit_status, limit_error) = api
        .call(
            Method::PATCH,
            &uri,
            Some(json!({ "link": "ftp://files.test" })),
        )
        .await;

    let (_, listed) = api
        .call(Method::GET, "/platform/announcements?limit=50", None)
        .await;
    let stored = listed["data"].as_array().unwrap().clone();
    forget(&pool, &[&existing], &[&staff]).await;

    for (field, status, message) in refusals {
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}");
        assert!(message.contains(field), "{field}: {message}");
    }
    assert_eq!(patch_status, StatusCode::BAD_REQUEST);
    assert!(patch_error["message"].as_str().unwrap().contains("body"));
    assert_eq!(limit_status, StatusCode::BAD_REQUEST);
    assert!(limit_error["message"].as_str().unwrap().contains("link"));

    let mine: Vec<_> = stored
        .iter()
        .filter(|item| item["title"] == "t" || item["title"] == "ok" || item["title"] == "  ")
        .collect();
    assert!(mine.is_empty(), "{mine:?}");
    let kept = stored
        .iter()
        .find(|item| item["id"] == existing["id"])
        .expect("still there");
    assert_eq!(kept["title"], "a5 fine");
    assert_eq!(kept["body"], "body");
}

#[tokio::test]
async fn a6_publishing_twice_answers_409_and_keeps_the_first_date() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let draft = api.create("a6", "body").await;
    let first = api.publish(&draft["id"]).await;
    let uri = format!("/platform/announcements/{}", first["id"].as_str().unwrap());

    let (status, error) = api
        .call(
            Method::PUT,
            &format!("{uri}/status"),
            Some(json!({ "status": "published" })),
        )
        .await;
    let (_, listed) = api
        .call(Method::GET, "/platform/announcements?limit=50", None)
        .await;
    let again = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == first["id"])
        .cloned()
        .expect("still there");
    forget(&pool, &[&first], &[&staff]).await;

    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert!(first["published_at"].is_string());
    assert_eq!(again["published_at"], first["published_at"]);
}

#[tokio::test]
async fn a7_each_write_adds_one_fleet_trail_entry_and_none_carries_the_body() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let trail = || async {
        sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
            "SELECT action, change_before::text, change_after::text FROM fleet_audit_log \
             WHERE actor_subject = $1 ORDER BY recorded_at, id",
        )
        .bind(staff.id.to_string())
        .fetch_all(&pool)
        .await
        .expect("the trail")
    };

    let created = api.create("a7 title", "a7 sentence nobody else uses").await;
    let uri = format!(
        "/platform/announcements/{}",
        created["id"].as_str().unwrap()
    );
    let after_create = trail().await.len();
    api.call(
        Method::PATCH,
        &uri,
        Some(json!({ "body": "a7 another sentence nobody else uses" })),
    )
    .await;
    let after_update = trail().await.len();
    api.publish(&created["id"]).await;
    let after_publish = trail().await.len();
    api.call(
        Method::PUT,
        &format!("{uri}/status"),
        Some(json!({ "status": "published" })),
    )
    .await;
    let after_refused = trail().await.len();
    let (deleted, _) = api.call(Method::DELETE, &uri, None).await;
    let entries = trail().await;
    forget(&pool, &[], &[&staff]).await;

    assert_eq!(
        [after_create, after_update, after_publish, after_refused],
        [1, 2, 3, 3]
    );
    assert_eq!(deleted, StatusCode::NO_CONTENT);
    let actions: Vec<_> = entries.iter().map(|entry| entry.0.as_str()).collect();
    assert_eq!(
        actions,
        [
            "announcement.created",
            "announcement.updated",
            "announcement.published",
            "announcement.deleted"
        ]
    );
    for (_, before, after) in &entries {
        let written = format!("{before:?}{after:?}");
        assert!(!written.contains("sentence"), "{written}");
    }
}

#[tokio::test]
async fn a_patch_keeps_an_absent_link_and_clears_a_null_one() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let (_, created) = api
        .call(
            Method::POST,
            "/platform/announcements",
            Some(json!({ "title": "link", "body": "b", "link": "https://autharie.fr/docs" })),
        )
        .await;
    let uri = format!(
        "/platform/announcements/{}",
        created["data"]["id"].as_str().unwrap()
    );

    let (_, kept) = api
        .call(Method::PATCH, &uri, Some(json!({ "title": "renamed" })))
        .await;
    let (_, cleared) = api
        .call(Method::PATCH, &uri, Some(json!({ "link": null })))
        .await;
    forget(&pool, &[&created["data"]], &[&staff]).await;

    assert_eq!(created["data"]["status"], "draft");
    assert_eq!(created["data"]["published_at"], Value::Null);
    assert_eq!(kept["data"]["link"], "https://autharie.fr/docs");
    assert_eq!(kept["data"]["title"], "renamed");
    assert_eq!(cleared["data"]["link"], Value::Null);
}

#[tokio::test]
async fn an_unknown_id_is_404_an_unknown_field_or_status_is_refused_and_delete_works_in_both_statuses()
 {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let unknown = format!("/platform/announcements/{}", Uuid::new_v4());

    let (patch, _) = api
        .call(Method::PATCH, &unknown, Some(json!({ "title": "x" })))
        .await;
    let (publish, _) = api
        .call(
            Method::PUT,
            &format!("{unknown}/status"),
            Some(json!({ "status": "published" })),
        )
        .await;
    let (delete, _) = api.call(Method::DELETE, &unknown, None).await;

    let draft = api.create("refused fields", "b").await;
    let draft_uri = format!("/platform/announcements/{}", draft["id"].as_str().unwrap());
    let (extra, _) = api
        .call(
            Method::POST,
            "/platform/announcements",
            Some(json!({ "title": "t", "body": "b", "audience": "all" })),
        )
        .await;
    let (extra_patch, _) = api
        .call(
            Method::PATCH,
            &draft_uri,
            Some(json!({ "status": "published" })),
        )
        .await;
    let (backwards, _) = api
        .call(
            Method::PUT,
            &format!("{draft_uri}/status"),
            Some(json!({ "status": "draft" })),
        )
        .await;

    let live = api.create("to delete", "b").await;
    api.publish(&live["id"]).await;
    let (delete_live, _) = api
        .call(
            Method::DELETE,
            &format!("/platform/announcements/{}", live["id"].as_str().unwrap()),
            None,
        )
        .await;
    let (delete_draft, _) = api.call(Method::DELETE, &draft_uri, None).await;
    forget(&pool, &[], &[&staff]).await;

    assert_eq!([patch, publish, delete], [StatusCode::NOT_FOUND; 3]);
    assert_eq!(extra, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(extra_patch, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(backwards, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(delete_live, StatusCode::NO_CONTENT);
    assert_eq!(delete_draft, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn the_lists_page_with_a_cursor_that_stops_on_the_last_page() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let mut made = Vec::new();
    for n in 0..3 {
        let draft = api.create(&format!("page {n}"), "b").await;
        made.push(api.publish(&draft["id"]).await);
    }

    let (_, first) = api.call(Method::GET, "/announcements?limit=2", None).await;
    let cursor = first["next_cursor"]
        .as_str()
        .expect("more to read")
        .to_string();
    let (_, second) = api
        .call(
            Method::GET,
            &format!(
                "/announcements?limit=2&cursor={}",
                cursor.replace('+', "%2B")
            ),
            None,
        )
        .await;
    let (bad, error) = api
        .call(Method::GET, "/announcements?cursor=nonsense", None)
        .await;
    let (staff_first, _) = api
        .call(Method::GET, "/platform/announcements?limit=1", None)
        .await;
    let refs: Vec<&Value> = made.iter().collect();
    forget(&pool, &refs, &[&staff]).await;

    assert_eq!(first["data"].as_array().unwrap().len(), 2);
    assert_eq!(first["data"][0]["title"], "page 2");
    assert_eq!(first["data"][1]["title"], "page 1");
    assert_ne!(second["data"][0]["id"], first["data"][1]["id"]);
    assert_eq!(bad, StatusCode::BAD_REQUEST);
    assert!(error["message"].as_str().unwrap().contains("cursor"));
    assert_eq!(staff_first, StatusCode::OK);
}
