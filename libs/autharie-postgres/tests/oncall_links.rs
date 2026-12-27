use autharie_domain::{
    CoreError,
    oncall::links::{ChatLinkRepository, ChatSystem, ChatUserId, LinkCode, OperatorSubject},
};
use autharie_persistence::with_tx;
use autharie_postgres::oncall::PostgresChatLinkRepository;
use chrono::{DateTime, Duration, SubsecRound, Utc};
use sqlx::PgPool;
use std::str::FromStr;
use uuid::Uuid;

mod support;
use support::pool;

fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(6)
}

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn chat_user() -> ChatUserId {
    let digits = Uuid::new_v4().as_u128().to_string();
    ChatUserId::from_str(&digits[..18]).expect("a snowflake")
}

fn subject() -> OperatorSubject {
    OperatorSubject::from_str(Uuid::new_v4().to_string().as_str()).expect("a subject")
}

async fn store_code(pool: &PgPool, user: &ChatUserId, expires_at: DateTime<Utc>) -> LinkCode {
    let code = LinkCode::generate().expect("a code");
    with_tx(pool, map_err, async |tx| {
        PostgresChatLinkRepository::new(&tx)
            .create_code(ChatSystem::Discord, user, code.hash(), expires_at)
            .await
    })
    .await
    .expect("stored");
    code
}

async fn consume(pool: &PgPool, code: &LinkCode, at: DateTime<Utc>) -> Option<ChatUserId> {
    with_tx(pool, map_err, async |tx| {
        PostgresChatLinkRepository::new(&tx)
            .consume_code(code.hash(), at)
            .await
    })
    .await
    .expect("consumed")
    .map(|(_, user)| user)
}

async fn link(pool: &PgPool, user: &ChatUserId, who: &OperatorSubject) {
    with_tx(pool, map_err, async |tx| {
        PostgresChatLinkRepository::new(&tx)
            .link(ChatSystem::Discord, user, who, now())
            .await
    })
    .await
    .expect("linked");
}

async fn subject_of(pool: &PgPool, user: &ChatUserId) -> Option<OperatorSubject> {
    with_tx(pool, map_err, async |tx| {
        PostgresChatLinkRepository::new(&tx)
            .subject_of(ChatSystem::Discord, user)
            .await
    })
    .await
    .expect("read")
}

#[tokio::test]
async fn a_code_is_consumed_once() {
    let Some(pool) = pool().await else {
        return;
    };
    let user = chat_user();
    let code = store_code(&pool, &user, now() + Duration::minutes(10)).await;

    assert_eq!(consume(&pool, &code, now()).await, Some(user));
    assert_eq!(consume(&pool, &code, now()).await, None);
}

#[tokio::test]
async fn an_expired_code_is_not_consumed() {
    let Some(pool) = pool().await else {
        return;
    };
    let expires_at = now() + Duration::minutes(10);
    let code = store_code(&pool, &chat_user(), expires_at).await;

    assert_eq!(consume(&pool, &code, expires_at).await, None);
    assert_eq!(
        consume(&pool, &code, expires_at + Duration::hours(1)).await,
        None
    );
}

#[tokio::test]
async fn an_unknown_code_is_not_consumed() {
    let Some(pool) = pool().await else {
        return;
    };
    let unknown = LinkCode::generate().expect("a code");

    assert_eq!(consume(&pool, &unknown, now()).await, None);
}

#[tokio::test]
async fn linking_again_replaces_the_link_of_that_chat_user() {
    let Some(pool) = pool().await else {
        return;
    };
    let user = chat_user();
    let (first, second) = (subject(), subject());

    link(&pool, &user, &first).await;
    link(&pool, &user, &second).await;

    assert_eq!(subject_of(&pool, &user).await, Some(second));
}

#[tokio::test]
async fn a_subject_holds_one_chat_user() {
    let Some(pool) = pool().await else {
        return;
    };
    let (earlier, later) = (chat_user(), chat_user());
    let who = subject();

    link(&pool, &earlier, &who).await;
    link(&pool, &later, &who).await;

    assert_eq!(subject_of(&pool, &earlier).await, None);
    assert_eq!(subject_of(&pool, &later).await, Some(who));
}

#[tokio::test]
async fn the_database_refuses_two_chat_users_for_one_subject() {
    let Some(pool) = pool().await else {
        return;
    };
    let who = subject();
    link(&pool, &chat_user(), &who).await;

    let duplicate = sqlx::query(
        "INSERT INTO oncall_chat_links (system, chat_user_id, subject, linked_at) \
         VALUES ('discord', $1, $2, now())",
    )
    .bind(chat_user().as_str())
    .bind(who.as_str())
    .execute(&pool)
    .await;

    assert!(duplicate.is_err());
}

#[tokio::test]
async fn unlinking_says_whether_there_was_a_link() {
    let Some(pool) = pool().await else {
        return;
    };
    let user = chat_user();
    link(&pool, &user, &subject()).await;

    let unlink = |pool: PgPool, user: ChatUserId| async move {
        with_tx(&pool, map_err, async |tx| {
            PostgresChatLinkRepository::new(&tx)
                .unlink(ChatSystem::Discord, &user)
                .await
        })
        .await
        .expect("unlinked")
    };

    assert!(unlink(pool.clone(), user.clone()).await);
    assert!(!unlink(pool.clone(), user.clone()).await);
    assert_eq!(subject_of(&pool, &user).await, None);
}
