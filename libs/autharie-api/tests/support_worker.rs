use std::str::FromStr;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};

use autharie_api::{
    args::Args,
    state::AppState,
    support::{DELIVERY_HEADER, EVENT_HEADER, SIGNATURE_HEADER, SupportRuntime, signature},
    support_worker::tick,
};
use autharie_auth::{Identity, User};
use autharie_core::{
    AutharieService,
    organisation::OrganisationId,
    support::{
        BoundedJson, Category, MessageBody, Scope, Severity, Subject, TicketId,
        commands::CreateTicketCommand, ports::SupportService,
    },
};
use autharie_egress::{GuardedClient, Policy, Settings, SystemLookup};
use axum::{Router, extract::State, http::HeaderMap, routing::post};
use chrono::{DateTime, Utc};
use sqlx::{Connection, PgConnection, PgPool, postgres::PgPoolOptions};
use tokio::net::TcpListener;
use uuid::Uuid;

const SERIAL_LOCK: i64 = 7_207_120_704;
const VIEW_MEMBERS: i64 = 1 << 6;
const SECRET: &str = "worker-secret";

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

#[derive(Clone)]
struct Received {
    event: String,
    delivery: Uuid,
    signature: String,
    body: Vec<u8>,
}

struct Endpoint {
    url: String,
    status: Arc<AtomicU16>,
    seen: Arc<Mutex<Vec<Received>>>,
}

impl Endpoint {
    async fn start(status: u16) -> Self {
        #[derive(Clone)]
        struct Shared {
            status: Arc<AtomicU16>,
            seen: Arc<Mutex<Vec<Received>>>,
        }

        let shared = Shared {
            status: Arc::new(AtomicU16::new(status)),
            seen: Arc::default(),
        };
        let app = Router::new()
            .route(
                "/hook",
                post(
                    async |State(shared): State<Shared>,
                           headers: HeaderMap,
                           body: axum::body::Bytes| {
                        let text = |name: &str| headers[name].to_str().unwrap().to_string();
                        shared.seen.lock().unwrap().push(Received {
                            event: text(EVENT_HEADER),
                            delivery: text(DELIVERY_HEADER).parse().unwrap(),
                            signature: text(SIGNATURE_HEADER),
                            body: body.to_vec(),
                        });
                        axum::http::StatusCode::from_u16(shared.status.load(Ordering::SeqCst))
                            .unwrap()
                    },
                ),
            )
            .with_state(shared.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        Self {
            url,
            status: shared.status,
            seen: shared.seen,
        }
    }

    fn runtime(&self) -> SupportRuntime {
        let client =
            GuardedClient::with(SystemLookup, Policy::local_testing(), Settings::default())
                .unwrap();
        SupportRuntime::with(client, &self.url, SECRET)
    }

    fn deliveries_of(&self, ids: &[Uuid]) -> Vec<Received> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|received| ids.contains(&received.delivery))
            .cloned()
            .collect()
    }
}

fn state(pool: &PgPool, runtime: Option<SupportRuntime>) -> AppState {
    AppState {
        args: Arc::new(Args::default()),
        service: AutharieService::new(pool.clone()),
        certificate_source: None,
        quickwit_search: None,
        quickwit_traces: None,
        billing: None,
        support: runtime.map(Arc::new),
        dataplane_releases: None,
        dump_store: None,
    }
}

struct Member {
    user: Uuid,
    organisation: Uuid,
}

impl Member {
    async fn seed(pool: &PgPool) -> Self {
        let user = Uuid::new_v4();
        let organisation = Uuid::new_v4();
        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'Ada', $3)")
            .bind(user)
            .bind(format!("{user}@support-worker.test"))
            .bind(user.to_string())
            .execute(pool)
            .await
            .expect("a user");
        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, 'support worker', $2, $3, 'active', 'free', 5, 5, 5, now(), now())",
        )
        .bind(organisation)
        .bind(organisation.to_string())
        .bind(user)
        .execute(pool)
        .await
        .expect("an organisation");

        let member = Uuid::new_v4();
        let role = Uuid::new_v4();
        sqlx::query("INSERT INTO members (id, user_id, organisation_id) VALUES ($1, $2, $3)")
            .bind(member)
            .bind(user)
            .bind(organisation)
            .execute(pool)
            .await
            .expect("a member");
        sqlx::query(
            "INSERT INTO roles (id, name, permissions, organisation_id) VALUES ($1, $2, $3, $4)",
        )
        .bind(role)
        .bind(format!("role-{role}"))
        .bind(VIEW_MEMBERS)
        .bind(organisation)
        .execute(pool)
        .await
        .expect("a role");
        sqlx::query("INSERT INTO member_roles (member_id, role_id) VALUES ($1, $2)")
            .bind(member)
            .bind(role)
            .execute(pool)
            .await
            .expect("a grant");

        Self { user, organisation }
    }

    fn identity(&self) -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: self.user.to_string(),
            username: "support".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn org(&self) -> OrganisationId {
        OrganisationId(self.organisation)
    }

    async fn open(&self, state: &AppState) -> TicketId {
        let thread = state
            .service
            .create_ticket(
                self.identity(),
                self.org(),
                CreateTicketCommand {
                    scope: Scope::Organisation,
                    category: Category::from_str("outage").unwrap(),
                    severity: Severity::Blocked,
                    subject: Subject::from_str("It is down").unwrap(),
                    description: MessageBody::from_str("Since noon").unwrap(),
                    application: None,
                    context: BoundedJson::empty_object(),
                    hints: BoundedJson::empty_array(),
                },
            )
            .await
            .expect("a ticket");

        thread.ticket.id
    }

    async fn reply(&self, state: &AppState, ticket: TicketId) {
        state
            .service
            .reply(
                self.identity(),
                self.org(),
                ticket,
                MessageBody::from_str("any news").unwrap(),
            )
            .await
            .expect("a reply");
    }

    async fn forget(&self, pool: &PgPool) {
        for sql in [
            "DELETE FROM support_outbox WHERE ticket_id IN \
             (SELECT id FROM support_tickets WHERE organisation_id = $1)",
            "DELETE FROM support_messages WHERE ticket_id IN \
             (SELECT id FROM support_tickets WHERE organisation_id = $1)",
            "DELETE FROM support_tickets WHERE organisation_id = $1",
            "DELETE FROM member_roles WHERE member_id IN \
             (SELECT id FROM members WHERE organisation_id = $1)",
            "DELETE FROM members WHERE organisation_id = $1",
            "DELETE FROM roles WHERE organisation_id = $1",
            "DELETE FROM organisations WHERE id = $1",
        ] {
            sqlx::query(sql)
                .bind(self.organisation)
                .execute(pool)
                .await
                .expect("cleanup");
        }
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(self.user)
            .execute(pool)
            .await
            .expect("cleanup");
    }
}

#[derive(Debug, PartialEq)]
struct OutboxRow {
    id: Uuid,
    event: String,
    state: String,
    attempts: i32,
    last_error: Option<String>,
    sent: bool,
}

async fn outbox(pool: &PgPool, ticket: TicketId) -> Vec<OutboxRow> {
    let rows: Vec<(Uuid, String, String, i32, Option<String>, bool)> = sqlx::query_as(
        "SELECT id, event, state, attempts, last_error, sent_at IS NOT NULL \
         FROM support_outbox WHERE ticket_id = $1 ORDER BY created_at, id",
    )
    .bind(ticket.0)
    .fetch_all(pool)
    .await
    .expect("the outbox");

    rows.into_iter()
        .map(|(id, event, state, attempts, last_error, sent)| OutboxRow {
            id,
            event,
            state,
            attempts,
            last_error,
            sent,
        })
        .collect()
}

async fn drain(pool: &PgPool, now: DateTime<Utc>) {
    let sink = Endpoint::start(204).await;
    let state = state(pool, Some(sink.runtime()));
    for _ in 0..20 {
        if tick(&state, now).await.expect("a tick") == 0 {
            return;
        }
    }
}

fn ids(rows: &[OutboxRow]) -> Vec<Uuid> {
    rows.iter().map(|row| row.id).collect()
}

fn soon() -> DateTime<Utc> {
    Utc::now() + chrono::Duration::seconds(5)
}

#[tokio::test]
async fn a_created_ticket_is_delivered_signed_then_marked_sent() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    drain(&pool, soon()).await;
    let endpoint = Endpoint::start(204).await;
    let state = state(&pool, Some(endpoint.runtime()));
    let ada = Member::seed(&pool).await;
    let ticket = ada.open(&state).await;
    let mine = ids(&outbox(&pool, ticket).await);

    tick(&state, soon()).await.expect("a tick");

    let delivered = endpoint.deliveries_of(&mine);
    assert_eq!(delivered.len(), 1);
    let received = &delivered[0];
    assert_eq!(received.event, "ticket.created");
    assert_eq!(received.delivery, mine[0]);
    let timestamp: u64 = received
        .signature
        .strip_prefix("t=")
        .and_then(|rest| rest.split(',').next())
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        received.signature,
        signature(SECRET, timestamp, &received.body)
    );
    let payload: serde_json::Value = serde_json::from_slice(&received.body).unwrap();
    assert_eq!(payload["id"], mine[0].to_string());
    let rows = outbox(&pool, ticket).await;
    assert_eq!((rows[0].state.as_str(), rows[0].sent), ("sent", true));

    ada.forget(&pool).await;
}

#[tokio::test]
async fn a_failed_delivery_is_retried_with_the_same_id_and_body() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    drain(&pool, soon()).await;
    let endpoint = Endpoint::start(500).await;
    let state = state(&pool, Some(endpoint.runtime()));
    let ada = Member::seed(&pool).await;
    let ticket = ada.open(&state).await;
    let mine = ids(&outbox(&pool, ticket).await);
    let now = soon();

    tick(&state, now).await.expect("a tick");
    let first = outbox(&pool, ticket).await;
    tick(&state, now).await.expect("a tick");
    let too_early = endpoint.deliveries_of(&mine).len();
    tick(&state, now + chrono::Duration::minutes(2))
        .await
        .expect("a tick");
    let second = outbox(&pool, ticket).await;

    assert_eq!(too_early, 1, "the back-off holds the retry back");
    assert_eq!(first[0].attempts, 1);
    assert_eq!(first[0].state, "pending");
    assert_eq!(
        first[0].last_error.as_deref(),
        Some("the endpoint answered 500")
    );
    assert_eq!(second[0].attempts, 2);
    let delivered = endpoint.deliveries_of(&mine);
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[0].delivery, delivered[1].delivery);
    assert_eq!(delivered[0].body, delivered[1].body);

    endpoint.status.store(204, Ordering::SeqCst);
    tick(&state, now + chrono::Duration::hours(1))
        .await
        .expect("a tick");
    let sent = outbox(&pool, ticket).await;
    assert_eq!((sent[0].state.as_str(), sent[0].sent), ("sent", true));
    assert_eq!(endpoint.deliveries_of(&mine).len(), 3);

    ada.forget(&pool).await;
}

#[tokio::test]
async fn a_reply_is_sent_only_after_the_earlier_event_of_its_ticket() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    drain(&pool, soon()).await;
    let endpoint = Endpoint::start(500).await;
    let state = state(&pool, Some(endpoint.runtime()));
    let ada = Member::seed(&pool).await;
    let ticket = ada.open(&state).await;
    ada.reply(&state, ticket).await;
    let mine = ids(&outbox(&pool, ticket).await);
    let now = soon();

    tick(&state, now).await.expect("a tick");
    tick(&state, now + chrono::Duration::minutes(2))
        .await
        .expect("a tick");
    let while_failing: Vec<_> = endpoint
        .deliveries_of(&mine)
        .into_iter()
        .map(|received| received.event)
        .collect();
    let blocked = outbox(&pool, ticket).await;

    endpoint.status.store(204, Ordering::SeqCst);
    let later = now + chrono::Duration::hours(1);
    tick(&state, later).await.expect("a tick");
    let after_first = endpoint.deliveries_of(&mine).len();
    tick(&state, later).await.expect("a tick");
    let events: Vec<_> = endpoint
        .deliveries_of(&mine)
        .into_iter()
        .map(|received| received.event)
        .collect();

    assert_eq!(while_failing, ["ticket.created", "ticket.created"]);
    assert_eq!(
        (blocked[1].state.as_str(), blocked[1].attempts),
        ("pending", 0)
    );
    assert_eq!(after_first, 3);
    assert_eq!(
        events,
        [
            "ticket.created",
            "ticket.created",
            "ticket.created",
            "message.created"
        ]
    );
    assert!(outbox(&pool, ticket).await.iter().all(|row| row.sent));

    ada.forget(&pool).await;
}

#[tokio::test]
async fn an_event_is_given_up_after_eight_failures() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    drain(&pool, soon()).await;
    let endpoint = Endpoint::start(500).await;
    let state = state(&pool, Some(endpoint.runtime()));
    let ada = Member::seed(&pool).await;
    let ticket = ada.open(&state).await;
    let mine = ids(&outbox(&pool, ticket).await);
    let mut now = soon();

    for _ in 0..8 {
        tick(&state, now).await.expect("a tick");
        now += chrono::Duration::hours(13);
    }
    tick(&state, now).await.expect("a tick");

    let rows = outbox(&pool, ticket).await;
    assert_eq!((rows[0].state.as_str(), rows[0].attempts), ("failed", 8));
    assert!(!rows[0].sent);
    assert_eq!(endpoint.deliveries_of(&mine).len(), 8);

    ada.forget(&pool).await;
}

#[tokio::test]
async fn without_an_endpoint_nothing_is_sent_and_events_stay_pending() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = serial().await;
    drain(&pool, soon()).await;
    let endpoint = Endpoint::start(204).await;
    let state = state(&pool, None);
    let ada = Member::seed(&pool).await;
    let ticket = ada.open(&state).await;
    let mine = ids(&outbox(&pool, ticket).await);

    let handled = tick(&state, soon()).await.expect("a tick");

    assert_eq!(handled, 0);
    assert!(endpoint.deliveries_of(&mine).is_empty());
    let rows = outbox(&pool, ticket).await;
    assert_eq!((rows[0].state.as_str(), rows[0].attempts), ("pending", 0));
    assert_eq!(rows[0].event, "ticket.created");

    ada.forget(&pool).await;
}
