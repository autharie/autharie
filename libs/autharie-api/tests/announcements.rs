mod support;

use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::{
        announcements::{
            click::record_announcement_click_handler,
            image::announcement_image_handler,
            list_announcements::list_announcements_handler,
            mark_seen::{mark_announcement_seen_handler, mark_announcements_seen_handler},
            unread::unread_announcements_handler,
        },
        platform::announcements::{
            create_announcement_handler, delete_announcement_handler,
            list_platform_announcements_handler, publish_announcement_handler,
            remove_announcement_image_handler, set_announcement_image_handler,
            unpublish_announcement_handler, update_announcement_handler,
        },
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::{AnnouncementImages, AutharieService, MemoryAnnouncementImages};
use axum::{
    Extension, Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode},
};
use axum_extra::routing::RouterExt;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

use support::as_stored;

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

    async fn seed_member(pool: &PgPool, organisation: Uuid) -> Self {
        let member = Self::seed(pool, false).await;
        sqlx::query("INSERT INTO members (id, user_id, organisation_id) VALUES ($1, $2, $3)")
            .bind(Uuid::new_v4())
            .bind(member.id)
            .bind(organisation)
            .execute(pool)
            .await
            .expect("a membership");

        member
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
        self.app_storing(
            pool,
            AnnouncementImages::Memory(MemoryAnnouncementImages::default()),
        )
    }

    fn app_storing(&self, pool: &PgPool, images: AnnouncementImages) -> Client {
        Client(
            Router::new()
                .typed_get(list_announcements_handler)
                .typed_get(unread_announcements_handler)
                .typed_put(mark_announcements_seen_handler)
                .typed_put(mark_announcement_seen_handler)
                .typed_put(record_announcement_click_handler)
                .typed_get(list_platform_announcements_handler)
                .typed_post(create_announcement_handler)
                .typed_patch(update_announcement_handler)
                .typed_put(publish_announcement_handler)
                .typed_delete(unpublish_announcement_handler)
                .typed_put(set_announcement_image_handler)
                .typed_delete(remove_announcement_image_handler)
                .typed_delete(delete_announcement_handler)
                .layer(Extension(self.identity()))
                .typed_get(announcement_image_handler)
                .with_state(AppState {
                    args: Arc::new(Args::default()),
                    service: AutharieService::new(pool.clone()).with_announcement_images(images),
                    certificate_source: None,
                    quickwit_search: None,
                    quickwit_traces: None,
                    billing: None,
                    support: None,
                    dataplane_releases: None,
                    dump_store: None,
                }),
        )
    }
}

struct Client(Router);

fn announcement(title: &str) -> Value {
    json!({
        "title": title,
        "category": "new",
        "points": [{ "icon": "rocket", "title": "A point", "text": "What changed." }],
        "audience": { "kind": "everyone" },
    })
}

fn with(mut body: Value, field: &str, value: Value) -> Value {
    body[field] = value;
    body
}

fn uri_of(announcement: &Value) -> String {
    format!(
        "/platform/announcements/{}",
        announcement["id"].as_str().unwrap()
    )
}

fn png(length: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.resize(length.max(bytes.len()), 0);
    bytes
}

fn jpeg() -> Vec<u8> {
    vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F']
}

fn ids(listed: &Value) -> Vec<Value> {
    listed["data"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|item| item["id"].clone())
        .collect()
}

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

    async fn raw(
        &self,
        method: Method,
        uri: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", content_type)
            .body(Body::from(body))
            .expect("a request");

        let response = self.0.clone().oneshot(request).await.expect("a response");
        let (status, headers) = (response.status(), response.headers().clone());
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");

        (status, headers, bytes.to_vec())
    }

    async fn upload(&self, announcement: &Value, image: Vec<u8>) -> (StatusCode, Value) {
        let (status, _, answer) = self
            .raw(
                Method::PUT,
                &format!("{}/image", uri_of(announcement)),
                "application/octet-stream",
                image,
            )
            .await;

        (
            status,
            serde_json::from_slice(&answer).unwrap_or(Value::Null),
        )
    }

    async fn image(&self, path: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        self.raw(Method::GET, path, "application/json", Vec::new())
            .await
    }

    async fn create(&self, body: Value) -> Value {
        let (status, created) = self
            .call(Method::POST, "/platform/announcements", Some(body))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        created["data"].clone()
    }

    async fn publish(&self, announcement: &Value) -> Value {
        let (status, published) = self
            .call(
                Method::PUT,
                &format!("{}/publication", uri_of(announcement)),
                Some(json!({})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{published}");

        published["data"].clone()
    }

    async fn live(&self, body: Value) -> Value {
        let created = self.create(body).await;

        self.publish(&created).await
    }

    async fn unread(&self) -> Value {
        let (status, unread) = self.call(Method::GET, "/announcements/unread", None).await;
        assert_eq!(status, StatusCode::OK, "{unread}");

        unread["data"].clone()
    }

    async fn listed(&self) -> Vec<Value> {
        let (status, listed) = self
            .call(Method::GET, "/announcements?limit=50", None)
            .await;
        assert_eq!(status, StatusCode::OK, "{listed}");

        ids(&listed)
    }

    async fn staff_view(&self, announcement: &Value) -> Value {
        let (status, listed) = self
            .call(Method::GET, "/platform/announcements?limit=50", None)
            .await;
        assert_eq!(status, StatusCode::OK, "{listed}");

        listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == announcement["id"])
            .cloned()
            .unwrap_or(Value::Null)
    }
}

async fn an_organisation(pool: &PgPool, owner: &Person) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'announcements', $2, $3, 'active', 'free', 5, 5, 5, now(), now())",
    )
    .bind(id)
    .bind(id.to_string())
    .bind(owner.id)
    .execute(pool)
    .await
    .expect("an organisation");

    id
}

async fn stored(pool: &PgPool, statement: &str, announcement: &Value) {
    sqlx::query(statement)
        .bind(Uuid::parse_str(announcement["id"].as_str().unwrap()).unwrap())
        .execute(pool)
        .await
        .expect("the row");
}

async fn forget(
    pool: &PgPool,
    announcements: &[&Value],
    organisations: &[Uuid],
    people: &[&Person],
) {
    for announcement in announcements {
        stored(
            pool,
            "DELETE FROM announcements WHERE id = $1",
            announcement,
        )
        .await;
    }
    for organisation in organisations {
        sqlx::query("DELETE FROM organisations WHERE id = $1")
            .bind(organisation)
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
async fn spec_ann2_1_an_announcement_for_an_organisation_reaches_only_its_members() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let (a, b) = (
        an_organisation(&pool, &staff).await,
        an_organisation(&pool, &staff).await,
    );
    let in_a = Person::seed_member(&pool, a).await;
    let in_b = Person::seed_member(&pool, b).await;
    let (staff_api, a_api, b_api) = (
        staff.app(&pool).await,
        in_a.app(&pool).await,
        in_b.app(&pool).await,
    );

    let for_a = staff_api
        .live(with(
            announcement("for a"),
            "audience",
            json!({ "kind": "organisations", "organisation_ids": [a] }),
        ))
        .await;
    let (unknown, refused) = staff_api
        .call(
            Method::POST,
            "/platform/announcements",
            Some(with(
                announcement("for nobody"),
                "audience",
                json!({ "kind": "organisations", "organisation_ids": [Uuid::new_v4()] }),
            )),
        )
        .await;
    let (seen_by_a, seen_by_b) = (a_api.listed().await, b_api.listed().await);
    let (unread_a, unread_b) = (a_api.unread().await, b_api.unread().await);
    let staff_view = staff_api.staff_view(&for_a).await;
    forget(&pool, &[&for_a], &[a, b], &[&in_a, &in_b, &staff]).await;

    assert!(seen_by_a.contains(&for_a["id"]));
    assert!(!seen_by_b.contains(&for_a["id"]));
    assert_eq!(unread_a["count"], 1);
    assert_eq!(unread_b["count"], 0);
    assert_eq!(
        staff_view["audience"],
        json!({ "kind": "organisations", "organisation_ids": [a] })
    );
    assert_eq!(unknown, StatusCode::BAD_REQUEST);
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("audience.organisation_ids")
    );
}

#[tokio::test]
async fn spec_ann2_2_and_3_a_scheduled_announcement_waits_for_its_date_and_an_expired_one_is_gone()
{
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let user = Person::seed(&pool, false).await;
    sqlx::query("UPDATE users SET created_at = now() - interval '1 day' WHERE id = $1")
        .bind(user.id)
        .execute(&pool)
        .await
        .expect("an older account");
    let (staff_api, user_api) = (staff.app(&pool).await, user.app(&pool).await);
    let draft = staff_api.create(announcement("later")).await;
    let in_an_hour = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();

    let (status, scheduled) = staff_api
        .call(
            Method::PUT,
            &format!("{}/publication", uri_of(&draft)),
            Some(json!({ "at": in_an_hour })),
        )
        .await;
    let while_scheduled = (user_api.listed().await, user_api.unread().await);

    stored(
        &pool,
        "UPDATE announcements SET published_at = now() - interval '1 second', \
         expires_at = now() + interval '1 hour' WHERE id = $1",
        &draft,
    )
    .await;
    let once_due = (
        user_api.listed().await,
        user_api.unread().await,
        staff_api.staff_view(&draft).await,
    );

    stored(
        &pool,
        "UPDATE announcements SET published_at = now() - interval '2 hours', \
         expires_at = now() - interval '1 second' WHERE id = $1",
        &draft,
    )
    .await;
    let once_ended = (
        user_api.listed().await,
        user_api.unread().await,
        staff_api.staff_view(&draft).await,
    );
    forget(&pool, &[&draft], &[], &[&staff, &user]).await;

    assert_eq!(status, StatusCode::OK, "{scheduled}");
    assert_eq!(scheduled["data"]["state"], "scheduled");
    assert!(!while_scheduled.0.contains(&draft["id"]));
    assert_eq!(while_scheduled.1["count"], 0);
    assert!(once_due.0.contains(&draft["id"]));
    assert_eq!(once_due.1["count"], 1);
    assert_eq!(once_due.2["state"], "live");
    assert!(!once_ended.0.contains(&draft["id"]));
    assert_eq!(once_ended.1["count"], 0);
    assert_eq!(once_ended.2["state"], "expired");
}

#[tokio::test]
async fn spec_ann2_5_a_read_survives_unpublishing_editing_and_republishing() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let reader = Person::seed(&pool, false).await;
    let other = Person::seed(&pool, false).await;
    let (staff_api, reader_api, other_api) = (
        staff.app(&pool).await,
        reader.app(&pool).await,
        other.app(&pool).await,
    );
    let news = staff_api.live(announcement("news")).await;
    let publication = format!("{}/publication", uri_of(&news));

    let before = reader_api.unread().await;
    let (seen, _) = reader_api
        .call(Method::PUT, "/announcements/seen", None)
        .await;
    let (unpublished_status, unpublished) =
        staff_api.call(Method::DELETE, &publication, None).await;
    let while_unpublished = reader_api.listed().await;
    staff_api
        .call(
            Method::PATCH,
            &uri_of(&news),
            Some(json!({ "title": "news, corrected" })),
        )
        .await;
    let republished = staff_api.publish(&news).await;
    let (reader_after, other_after) = (reader_api.unread().await, other_api.unread().await);
    let listed_again = reader_api.listed().await;
    forget(&pool, &[&news], &[], &[&staff, &reader, &other]).await;

    assert_eq!(before["count"], 1);
    assert_eq!(seen, StatusCode::NO_CONTENT);
    assert_eq!(unpublished_status, StatusCode::OK, "{unpublished}");
    assert_eq!(unpublished["data"]["state"], "draft");
    assert_eq!(unpublished["data"]["published_at"], Value::Null);
    assert!(!while_unpublished.contains(&news["id"]));
    assert_eq!(republished["state"], "live");
    assert_eq!(republished["title"], "news, corrected");
    assert_eq!(republished["stats"]["views"], 1);
    assert!(listed_again.contains(&news["id"]));
    assert_eq!(reader_after["count"], 0);
    assert_eq!(other_after["count"], 1);
}

#[tokio::test]
async fn spec_ann2_6_an_important_announcement_is_handed_out_until_it_is_seen() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let reader = Person::seed(&pool, false).await;
    let (staff_api, reader_api) = (staff.app(&pool).await, reader.app(&pool).await);
    let ordinary = staff_api.live(announcement("ordinary")).await;
    let important = staff_api
        .live(with(
            with(
                announcement("maintenance tonight"),
                "important",
                json!(true),
            ),
            "category",
            json!("maintenance"),
        ))
        .await;

    let before = reader_api.unread().await;
    let seen_uri = format!("/announcements/{}/seen", important["id"].as_str().unwrap());
    let (first, _) = reader_api.call(Method::PUT, &seen_uri, None).await;
    let (again, _) = reader_api.call(Method::PUT, &seen_uri, None).await;
    let after = reader_api.unread().await;
    forget(&pool, &[&ordinary, &important], &[], &[&staff, &reader]).await;

    assert_eq!(before["count"], 2);
    assert_eq!(before["important"]["id"], important["id"]);
    assert_eq!(before["important"]["category"], "maintenance");
    assert_eq!(before["important"]["important"], true);
    assert_eq!([first, again], [StatusCode::NO_CONTENT; 2]);
    assert_eq!(after["count"], 1);
    assert_eq!(after["important"], Value::Null);
}

#[tokio::test]
async fn spec_ann2_7_staff_sees_how_many_read_and_how_many_pressed_the_button() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let one = Person::seed(&pool, false).await;
    let two = Person::seed(&pool, false).await;
    let (staff_api, one_api, two_api) = (
        staff.app(&pool).await,
        one.app(&pool).await,
        two.app(&pool).await,
    );
    let news = staff_api
        .live(with(
            announcement("with a button"),
            "action",
            json!({ "label": "Open backups", "target": { "kind": "page", "page": "deployment.backups" } }),
        ))
        .await;
    let click = format!("/announcements/{}/click", news["id"].as_str().unwrap());

    one_api.call(Method::PUT, "/announcements/seen", None).await;
    let (first, _) = two_api.call(Method::PUT, &click, None).await;
    let (second, _) = two_api.call(Method::PUT, &click, None).await;
    let view = staff_api.staff_view(&news).await;
    let unread_after_click = two_api.unread().await;
    forget(&pool, &[&news], &[], &[&staff, &one, &two]).await;

    assert_eq!([first, second], [StatusCode::NO_CONTENT; 2]);
    assert_eq!(view["stats"], json!({ "views": 2, "clicks": 1 }));
    assert_eq!(
        view["action"],
        json!({ "label": "Open backups", "target": { "kind": "page", "page": "deployment.backups" } })
    );
    assert_eq!(unread_after_click["count"], 0);
}

#[tokio::test]
async fn spec_ann2_8_a_value_outside_its_bounds_answers_400_naming_the_field_and_stores_nothing() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let point = |field: &str, value: Value| {
        let mut point = json!({ "icon": "star", "title": "p", "text": "t" });
        point[field] = value;
        json!([point])
    };
    let seven: Vec<Value> = (0..7)
        .map(|_| json!({ "icon": "star", "title": "p", "text": "t" }))
        .collect();
    let title = "ann2-8 refused";
    let cases = [
        (
            "title",
            with(announcement(title), "title", json!("a".repeat(121))),
        ),
        (
            "category",
            with(announcement(title), "category", json!("urgent")),
        ),
        ("points", with(announcement(title), "points", json!([]))),
        ("points", with(announcement(title), "points", json!(seven))),
        (
            "points.title",
            with(
                announcement(title),
                "points",
                point("title", json!("a".repeat(61))),
            ),
        ),
        (
            "points.text",
            with(
                announcement(title),
                "points",
                point("text", json!("a".repeat(241))),
            ),
        ),
        (
            "points.icon",
            with(
                announcement(title),
                "points",
                point("icon", json!("unicorn")),
            ),
        ),
        (
            "action.label",
            with(
                announcement(title),
                "action",
                json!({ "label": "a".repeat(31), "target": { "kind": "page", "page": "deployment.backups" } }),
            ),
        ),
        (
            "action.url",
            with(
                announcement(title),
                "action",
                json!({ "label": "Open", "target": { "kind": "url", "url": "http://insecure.test" } }),
            ),
        ),
        (
            "action.page",
            with(
                announcement(title),
                "action",
                json!({ "label": "Open", "target": { "kind": "page", "page": "/o/1/deployments" } }),
            ),
        ),
        (
            "audience.organisation_ids",
            with(
                announcement(title),
                "audience",
                json!({ "kind": "organisations", "organisation_ids": [] }),
            ),
        ),
        (
            "expires_at",
            with(
                announcement(title),
                "expires_at",
                json!("2020-01-01T00:00:00Z"),
            ),
        ),
    ];

    let mut answers = Vec::new();
    for (field, body) in cases {
        let (status, error) = api
            .call(Method::POST, "/platform/announcements", Some(body))
            .await;
        answers.push((field, status, error["message"].to_string()));
    }
    let existing = api.create(announcement("ann2-8 kept")).await;
    let (patched, patch_error) = api
        .call(
            Method::PATCH,
            &uri_of(&existing),
            Some(json!({ "title": "changed", "points": [] })),
        )
        .await;
    let kept = api.staff_view(&existing).await;
    let stored_refused: i64 =
        sqlx::query_scalar("SELECT count(*) FROM announcements WHERE title LIKE 'ann2-8 refused%'")
            .fetch_one(&pool)
            .await
            .expect("a count");
    forget(&pool, &[&existing], &[], &[&staff]).await;

    for (field, status, message) in answers {
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {message}");
        assert!(message.contains(&format!("{field}:")), "{field}: {message}");
    }
    assert_eq!(patched, StatusCode::BAD_REQUEST);
    assert!(patch_error["message"].as_str().unwrap().contains("points:"));
    assert_eq!(kept["title"], "ann2-8 kept");
    assert_eq!(stored_refused, 0);
}

#[tokio::test]
async fn spec_ann2_9_an_image_too_heavy_or_of_another_kind_is_refused() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let created = api.create(announcement("ann2-9")).await;
    let uri = format!("{}/image", uri_of(&created));

    let (too_heavy, heavy_answer) = api.upload(&created, png(3 * 1024 * 1024)).await;
    let (svg, svg_answer) = api
        .upload(
            &created,
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".to_vec(),
        )
        .await;
    let (text, _, _) = api
        .raw(Method::PUT, &uri, "image/png", b"not an image".to_vec())
        .await;
    let (declared_svg, _, _) = api
        .raw(
            Method::PUT,
            &uri,
            "image/svg+xml",
            b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
        )
        .await;
    let kept = api.staff_view(&created).await;
    forget(&pool, &[&created], &[], &[&staff]).await;

    assert_eq!(too_heavy, StatusCode::PAYLOAD_TOO_LARGE, "{heavy_answer}");
    assert_eq!(svg, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{svg_answer}");
    assert_eq!(text, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(declared_svg, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(kept["image_path"], Value::Null);
}

#[tokio::test]
async fn spec_ann2_10_an_image_is_served_without_a_token_until_another_upload_replaces_it() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let created = api.live(announcement("ann2-10")).await;

    let (first_status, first) = api.upload(&created, png(64)).await;
    let first_path = first["data"]["image_path"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (read_status, headers, bytes) = api.image(&first_path).await;
    let read_by_users = api
        .call(Method::GET, "/announcements?limit=50", None)
        .await
        .1["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == created["id"])
        .map(|item| item["image_path"].clone());

    let (_, second) = api.upload(&created, jpeg()).await;
    let second_path = second["data"]["image_path"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (first_after, _, _) = api.image(&first_path).await;
    let (second_status, second_headers, _) = api.image(&second_path).await;

    let (removed_status, removed) = api
        .call(Method::DELETE, &format!("{}/image", uri_of(&created)), None)
        .await;
    let (second_after, _, _) = api.image(&second_path).await;
    forget(&pool, &[&created], &[], &[&staff]).await;

    assert_eq!(first_status, StatusCode::OK, "{first}");
    assert!(first_path.starts_with("/announcement-images/"), "{first}");
    assert_eq!(read_status, StatusCode::OK);
    assert_eq!(bytes, png(64));
    assert_eq!(headers["content-type"], "image/png");
    assert_eq!(
        headers["cache-control"],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert_eq!(read_by_users, Some(json!(first_path)));

    assert_ne!(first_path, second_path);
    assert_eq!(first_after, StatusCode::NOT_FOUND);
    assert_eq!(second_status, StatusCode::OK);
    assert_eq!(second_headers["content-type"], "image/jpeg");

    assert_eq!(removed_status, StatusCode::OK, "{removed}");
    assert_eq!(removed["data"]["image_path"], Value::Null);
    assert_eq!(second_after, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn deleting_an_announcement_takes_its_image_out_of_the_store() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let images = MemoryAnnouncementImages::default();
    let api = staff.app_storing(&pool, AnnouncementImages::Memory(images.clone()));
    let created = api.create(announcement("deleted with its image")).await;
    api.upload(&created, png(64)).await;
    let held_before = images.keys().len();

    let (deleted, _) = api.call(Method::DELETE, &uri_of(&created), None).await;
    forget(&pool, &[], &[], &[&staff]).await;

    assert_eq!(held_before, 1);
    assert_eq!(deleted, StatusCode::NO_CONTENT);
    assert!(images.keys().is_empty());
}

#[tokio::test]
async fn without_an_image_bucket_the_image_routes_answer_503_and_the_rest_works() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app_storing(&pool, AnnouncementImages::Unconfigured);
    let created = api.live(announcement("no bucket")).await;

    let (upload, answer) = api.upload(&created, png(64)).await;
    let (read, _, _) = api
        .image("/announcement-images/0123456789abcdef0123456789abcdef")
        .await;
    let (malformed, _, _) = api.image("/announcement-images/nope").await;
    let listed = api.listed().await;
    forget(&pool, &[&created], &[], &[&staff]).await;

    assert_eq!(upload, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(read, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(malformed, StatusCode::NOT_FOUND);
    assert!(listed.contains(&created["id"]));
}

#[tokio::test]
async fn spec_ann2_11_a_publication_that_makes_no_sense_is_refused() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let api = staff.app(&pool).await;
    let hour = |n: i64| (chrono::Utc::now() + chrono::Duration::hours(n)).to_rfc3339();
    let live = api.live(announcement("live")).await;
    let draft = api.create(announcement("draft")).await;
    let ending = api
        .create(with(announcement("ending"), "expires_at", json!(hour(1))))
        .await;
    let publication = |announcement: &Value| format!("{}/publication", uri_of(announcement));

    let (in_the_past, past_error) = api
        .call(
            Method::PUT,
            &publication(&draft),
            Some(json!({ "at": hour(-1) })),
        )
        .await;
    let (after_its_end, end_error) = api
        .call(
            Method::PUT,
            &publication(&ending),
            Some(json!({ "at": hour(2) })),
        )
        .await;
    let (end_before_start, _) = api
        .call(
            Method::PATCH,
            &uri_of(&live),
            Some(json!({ "expires_at": hour(-1) })),
        )
        .await;
    let (twice, _) = api
        .call(Method::PUT, &publication(&live), Some(json!({})))
        .await;
    let (never_published, _) = api.call(Method::DELETE, &publication(&draft), None).await;
    let untouched = api.staff_view(&live).await;
    forget(&pool, &[&live, &draft, &ending], &[], &[&staff]).await;

    assert_eq!(in_the_past, StatusCode::BAD_REQUEST);
    assert!(past_error["message"].as_str().unwrap().contains("at:"));
    assert_eq!(after_its_end, StatusCode::BAD_REQUEST);
    assert!(
        end_error["message"]
            .as_str()
            .unwrap()
            .contains("expires_at:")
    );
    assert_eq!(end_before_start, StatusCode::BAD_REQUEST);
    assert_eq!(twice, StatusCode::CONFLICT);
    assert_eq!(never_published, StatusCode::CONFLICT);
    assert_eq!(untouched["published_at"], as_stored(&live["published_at"]));
}

#[tokio::test]
async fn spec_ann2_12_seen_and_click_outside_the_audience_answer_404_and_store_nothing() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let a = an_organisation(&pool, &staff).await;
    let outsider = Person::seed(&pool, false).await;
    let (staff_api, outsider_api) = (staff.app(&pool).await, outsider.app(&pool).await);
    let for_a = staff_api
        .live(with(
            announcement("for a"),
            "audience",
            json!({ "kind": "organisations", "organisation_ids": [a] }),
        ))
        .await;
    let draft = staff_api.create(announcement("draft")).await;

    let mut statuses = Vec::new();
    for id in [
        for_a["id"].as_str().unwrap().to_string(),
        draft["id"].as_str().unwrap().to_string(),
        Uuid::new_v4().to_string(),
    ] {
        for verb in ["seen", "click"] {
            let (status, _) = outsider_api
                .call(Method::PUT, &format!("/announcements/{id}/{verb}"), None)
                .await;
            statuses.push(status);
        }
    }
    let reads: i64 =
        sqlx::query_scalar("SELECT count(*) FROM announcement_reads WHERE user_id = $1")
            .bind(outsider.id)
            .fetch_one(&pool)
            .await
            .expect("a count");
    forget(&pool, &[&for_a, &draft], &[a], &[&outsider, &staff]).await;

    assert_eq!(statuses, [StatusCode::NOT_FOUND; 6]);
    assert_eq!(reads, 0);
}

#[tokio::test]
async fn spec_ann2_14_each_write_adds_one_fleet_trail_entry_and_none_carries_a_point() {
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
    let sentence = |text: &str| json!([{ "icon": "star", "title": "A point", "text": text }]);

    let created = api
        .create(with(
            announcement("ann2-14 title"),
            "points",
            sentence("a sentence nobody else uses"),
        ))
        .await;
    let uri = uri_of(&created);
    let publication = format!("{uri}/publication");
    let in_an_hour = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    api.call(
        Method::PATCH,
        &uri,
        Some(json!({ "points": sentence("another sentence nobody else uses") })),
    )
    .await;
    api.call(Method::PUT, &publication, Some(json!({ "at": in_an_hour })))
        .await;
    api.call(Method::PUT, &publication, Some(json!({}))).await;
    let before_the_refusal = trail().await.len();
    api.call(Method::PUT, &publication, Some(json!({}))).await;
    let after_the_refusal = trail().await.len();
    api.call(Method::DELETE, &publication, None).await;
    api.upload(&created, png(64)).await;
    api.call(Method::DELETE, &format!("{uri}/image"), None)
        .await;
    let (deleted, _) = api.call(Method::DELETE, &uri, None).await;
    let entries = trail().await;
    forget(&pool, &[], &[], &[&staff]).await;

    assert_eq!([before_the_refusal, after_the_refusal], [4, 4]);
    assert_eq!(deleted, StatusCode::NO_CONTENT);
    let actions: Vec<_> = entries.iter().map(|entry| entry.0.as_str()).collect();
    assert_eq!(
        actions,
        [
            "announcement.created",
            "announcement.updated",
            "announcement.scheduled",
            "announcement.published",
            "announcement.unpublished",
            "announcement.image_set",
            "announcement.image_removed",
            "announcement.deleted"
        ]
    );
    for (_, before, after) in &entries {
        let written = format!("{before:?}{after:?}");
        assert!(!written.contains("sentence"), "{written}");
    }
}

#[tokio::test]
async fn spec_ann2_15_every_write_and_the_staff_list_refuse_a_caller_without_the_operator_role() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let nobody = Person::seed(&pool, false).await;
    let (staff_api, nobody_api) = (staff.app(&pool).await, nobody.app(&pool).await);
    let existing = staff_api.create(announcement("ann2-15")).await;
    let uri = uri_of(&existing);

    let cases = [
        (Method::GET, "/platform/announcements".to_string(), None),
        (
            Method::POST,
            "/platform/announcements".to_string(),
            Some(announcement("refused")),
        ),
        (Method::PATCH, uri.clone(), Some(json!({ "title": "x" }))),
        (Method::PUT, format!("{uri}/publication"), Some(json!({}))),
        (Method::DELETE, format!("{uri}/publication"), None),
        (Method::PUT, format!("{uri}/image"), Some(json!({}))),
        (Method::DELETE, format!("{uri}/image"), None),
        (Method::DELETE, uri.clone(), None),
    ];
    let mut statuses = Vec::new();
    for (method, uri, body) in cases {
        let (status, error) = nobody_api.call(method.clone(), &uri, body).await;
        statuses.push((method, uri, status, error["message"].to_string()));
    }
    let kept = staff_api.staff_view(&existing).await;
    forget(&pool, &[&existing], &[], &[&staff, &nobody]).await;

    for (method, uri, status, message) in statuses {
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert!(message.contains("operate_fleet") || message.contains("view_estate"));
    }
    assert_eq!(kept["title"], "ann2-15");
    assert_eq!(kept["state"], "draft");
}

#[tokio::test]
async fn a_reader_receives_the_content_the_v1_fields_and_nothing_about_the_audience() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let reader = Person::seed(&pool, false).await;
    let (staff_api, reader_api) = (staff.app(&pool).await, reader.app(&pool).await);
    let news = staff_api
        .live(with(
            with(
                announcement("with a link"),
                "points",
                json!([
                    { "icon": "rocket", "title": "Faster", "text": "Starts sooner." },
                    { "icon": "shield", "title": "Safer", "text": "<b>not markup</b>" },
                ]),
            ),
            "action",
            json!({ "label": "Read more", "target": { "kind": "url", "url": "https://autharie.fr/docs" } }),
        ))
        .await;

    let (_, listed) = reader_api
        .call(Method::GET, "/announcements?limit=50", None)
        .await;
    forget(&pool, &[&news], &[], &[&staff, &reader]).await;

    let item = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == news["id"])
        .expect("listed");
    assert_eq!(item["points"][1]["text"], "<b>not markup</b>");
    assert_eq!(item["points"][0]["icon"], "rocket");
    assert_eq!(
        item["body"],
        "Faster\nStarts sooner.\n\nSafer\n<b>not markup</b>"
    );
    assert_eq!(item["link"], "https://autharie.fr/docs");
    for hidden in ["audience", "state", "stats", "expires_at"] {
        assert!(item.get(hidden).is_none(), "{hidden}");
    }
}

#[tokio::test]
async fn a_patch_keeps_what_it_leaves_out_and_clears_what_it_nulls() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    let staff = Person::seed(&pool, true).await;
    let a = an_organisation(&pool, &staff).await;
    let api = staff.app(&pool).await;
    let in_an_hour = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
    let created = api
        .create(with(
            with(
                with(announcement("patched"), "expires_at", json!(in_an_hour)),
                "action",
                json!({ "label": "Read more", "target": { "kind": "url", "url": "https://autharie.fr/docs" } }),
            ),
            "audience",
            json!({ "kind": "organisations", "organisation_ids": [a] }),
        ))
        .await;
    let uri = uri_of(&created);

    let (_, kept) = api
        .call(Method::PATCH, &uri, Some(json!({ "title": "renamed" })))
        .await;
    let (_, cleared) = api
        .call(
            Method::PATCH,
            &uri,
            Some(json!({
                "action": null,
                "expires_at": null,
                "audience": { "kind": "everyone" },
                "important": true,
                "category": "fix",
            })),
        )
        .await;
    forget(&pool, &[&created], &[a], &[&staff]).await;

    assert_eq!(kept["data"]["title"], "renamed");
    assert_eq!(kept["data"]["action"], created["action"]);
    assert_eq!(
        kept["data"]["expires_at"],
        as_stored(&created["expires_at"])
    );
    assert_eq!(kept["data"]["audience"], created["audience"]);
    assert_eq!(cleared["data"]["title"], "renamed");
    assert_eq!(cleared["data"]["action"], Value::Null);
    assert_eq!(cleared["data"]["expires_at"], Value::Null);
    assert_eq!(cleared["data"]["audience"], json!({ "kind": "everyone" }));
    assert_eq!(cleared["data"]["important"], true);
    assert_eq!(cleared["data"]["category"], "fix");
}

#[tokio::test]
async fn an_unknown_id_is_404_an_unknown_field_is_refused_and_delete_works_in_any_state() {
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
            &format!("{unknown}/publication"),
            Some(json!({})),
        )
        .await;
    let (unpublish, _) = api
        .call(Method::DELETE, &format!("{unknown}/publication"), None)
        .await;
    let (delete, _) = api.call(Method::DELETE, &unknown, None).await;

    let draft = api.create(announcement("refused fields")).await;
    let (v1_body, _) = api
        .call(
            Method::POST,
            "/platform/announcements",
            Some(json!({ "title": "t", "body": "b" })),
        )
        .await;
    let (extra_patch, _) = api
        .call(
            Method::PATCH,
            &uri_of(&draft),
            Some(json!({ "published_at": null })),
        )
        .await;
    let (v1_status, _) = api
        .call(
            Method::PUT,
            &format!("{}/status", uri_of(&draft)),
            Some(json!({ "status": "published" })),
        )
        .await;

    let live = api.live(announcement("to delete")).await;
    let (delete_live, _) = api.call(Method::DELETE, &uri_of(&live), None).await;
    let (delete_draft, _) = api.call(Method::DELETE, &uri_of(&draft), None).await;
    forget(&pool, &[], &[], &[&staff]).await;

    assert_eq!(
        [patch, publish, unpublish, delete],
        [StatusCode::NOT_FOUND; 4]
    );
    assert_eq!(v1_body, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(extra_patch, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v1_status, StatusCode::NOT_FOUND);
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
        made.push(api.live(announcement(&format!("page {n}"))).await);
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
    let (staff_first, staff_page) = api
        .call(Method::GET, "/platform/announcements?limit=1", None)
        .await;
    let refs: Vec<&Value> = made.iter().collect();
    forget(&pool, &refs, &[], &[&staff]).await;

    assert_eq!(first["data"].as_array().unwrap().len(), 2);
    assert_eq!(first["data"][0]["title"], "page 2");
    assert_eq!(first["data"][1]["title"], "page 1");
    assert_ne!(second["data"][0]["id"], first["data"][1]["id"]);
    assert_eq!(bad, StatusCode::BAD_REQUEST);
    assert!(error["message"].as_str().unwrap().contains("cursor"));
    assert_eq!(staff_first, StatusCode::OK);
    assert_eq!(staff_page["data"][0]["state"], "live");
    assert!(staff_page["next_cursor"].is_string());
}
