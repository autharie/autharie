use std::{fmt, future::Future};

use autharie_auth::{Identity, OPERATOR_ROLE};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use rand::{TryRngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

use crate::CoreError;

pub const CODE_TTL_MINUTES: i64 = 10;
pub const ACTING_USERNAME_PREFIX: &str = "discord:";

const CODE_BYTES: usize = 32;
const CODE_CHARS: usize = 43;
const MAX_CHAT_USER_DIGITS: usize = 20;
const MAX_SUBJECT_CHARS: usize = 128;

fn invalid(reason: impl Into<String>) -> CoreError {
    CoreError::InvalidChatLink {
        reason: reason.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChatSystem {
    Discord,
}

impl ChatSystem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Discord => "discord",
        }
    }
}

impl TryFrom<&str> for ChatSystem {
    type Error = CoreError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        match raw {
            "discord" => Ok(Self::Discord),
            other => Err(invalid(format!("unknown chat system '{other}'"))),
        }
    }
}

impl fmt::Display for ChatSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A Discord snowflake.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChatUserId(String);

impl ChatUserId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for ChatUserId {
    type Error = CoreError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        if raw.is_empty()
            || raw.len() > MAX_CHAT_USER_DIGITS
            || !raw.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(invalid(format!(
                "a chat user id is 1 to {MAX_CHAT_USER_DIGITS} digits"
            )));
        }
        Ok(Self(raw.to_string()))
    }
}

impl fmt::Display for ChatUserId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The identity provider's id of an operator, `Identity::id()` of their user.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OperatorSubject(String);

impl OperatorSubject {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for OperatorSubject {
    type Error = CoreError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        if raw.is_empty() || raw.len() > MAX_SUBJECT_CHARS || !raw.bytes().all(plain) {
            return Err(invalid("an operator subject is a plain identifier"));
        }
        Ok(Self(raw.to_string()))
    }
}

impl fmt::Display for OperatorSubject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Who the bot acts for: `discord:<snowflake>`, as the header and the acting
/// identity's username both write it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatActor {
    pub system: ChatSystem,
    pub user: ChatUserId,
}

impl TryFrom<&str> for ChatActor {
    type Error = CoreError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        let user = raw
            .strip_prefix(ACTING_USERNAME_PREFIX)
            .ok_or_else(|| invalid("expected discord:<id>"))?;
        Ok(Self {
            system: ChatSystem::Discord,
            user: ChatUserId::try_from(user)?,
        })
    }
}

impl fmt::Display for ChatActor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.system, self.user)
    }
}

/// Shown once. Only its hash is stored.
#[derive(Clone, PartialEq, Eq)]
pub struct LinkCode(String);

impl fmt::Debug for LinkCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LinkCode(<redacted>)")
    }
}

impl LinkCode {
    pub fn generate() -> Result<Self, CoreError> {
        let mut bytes = [0u8; CODE_BYTES];
        OsRng.try_fill_bytes(&mut bytes).map_err(|_| {
            CoreError::InternalError("the system random source is unavailable".to_string())
        })?;
        Ok(Self(URL_SAFE_NO_PAD.encode(bytes)))
    }

    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        let well_formed = raw.len() == CODE_CHARS
            && URL_SAFE_NO_PAD
                .decode(raw)
                .is_ok_and(|bytes| bytes.len() == CODE_BYTES);
        if !well_formed {
            return Err(invalid("the link code is not valid"));
        }
        Ok(Self(raw.to_string()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn hash(&self) -> LinkCodeHash {
        LinkCodeHash(Sha256::digest(self.0.as_bytes()).into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinkCodeHash([u8; 32]);

impl fmt::Debug for LinkCodeHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LinkCodeHash(<redacted>)")
    }
}

impl LinkCodeHash {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        <[u8; 32]>::try_from(bytes).ok().map(Self)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

pub trait OperatorDirectory: Send + Sync {
    /// An error is not an answer: a caller that cannot be sure refuses.
    fn is_operator(
        &self,
        subject: &OperatorSubject,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}

#[cfg_attr(test, mockall::automock)]
pub trait ChatLinkRepository: Send + Sync {
    fn create_code(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
        code_hash: LinkCodeHash,
        expires_at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Marks the code used. Nothing is returned for an unknown, expired or
    /// already used one.
    fn consume_code(
        &self,
        code_hash: LinkCodeHash,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<(ChatSystem, ChatUserId)>, CoreError>> + Send;

    /// Replaces the link of that chat user, and any other chat user's link to
    /// the same subject.
    fn link(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
        subject: &OperatorSubject,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn subject_of(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
    ) -> impl Future<Output = Result<Option<OperatorSubject>, CoreError>> + Send;

    fn unlink(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}

/// What the request pipeline asks to let the bot act for a chat user. The
/// default refuses: a state that cannot resolve anyone resolves no one.
pub trait ChatActingResolver: Send + Sync {
    fn resolve_acting(
        &self,
        _system: ChatSystem,
        _chat_user: &ChatUserId,
    ) -> impl Future<Output = Result<OperatorSubject, CoreError>> + Send {
        async { Err(CoreError::ChatAccountNotLinked) }
    }
}

fn denied(reason: &str) -> CoreError {
    CoreError::PermissionDenied {
        reason: reason.to_string(),
    }
}

/// The chat user an acting identity stands for, when it is one.
fn acting_chat_user(identity: &Identity) -> Option<ChatActor> {
    let Identity::User(user) = identity else {
        return None;
    };
    user.act.as_ref()?.client_id.as_ref()?;
    ChatActor::try_from(user.username.as_str()).ok()
}

pub struct ChatLinkServiceImpl<R>
where
    R: ChatLinkRepository,
{
    links: R,
}

impl<R> ChatLinkServiceImpl<R>
where
    R: ChatLinkRepository,
{
    pub fn new(links: R) -> Self {
        Self { links }
    }

    pub async fn start_link(
        &self,
        identity: &Identity,
        chat_user: &ChatUserId,
        now: DateTime<Utc>,
    ) -> Result<(LinkCode, DateTime<Utc>), CoreError> {
        if !identity.is_oncall_bot() {
            return Err(denied("only the on-call bot starts a link"));
        }
        let code = LinkCode::generate()?;
        let expires_at = now + Duration::minutes(CODE_TTL_MINUTES);
        self.links
            .create_code(ChatSystem::Discord, chat_user, code.hash(), expires_at)
            .await?;
        Ok((code, expires_at))
    }

    pub async fn confirm_link(
        &self,
        identity: &Identity,
        code: &LinkCode,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        if !identity.is_user() || identity.is_delegated() || !identity.is_operator() {
            return Err(denied(
                "only an operator signed in themselves confirms a link",
            ));
        }
        let subject = OperatorSubject::try_from(identity.id())?;
        let Some((system, chat_user)) = self.links.consume_code(code.hash(), now).await? else {
            return Err(invalid("the link code is unknown, expired or already used"));
        };
        self.links.link(system, &chat_user, &subject, now).await
    }

    pub async fn unlink(
        &self,
        identity: &Identity,
        system: ChatSystem,
        chat_user: &ChatUserId,
    ) -> Result<(), CoreError> {
        match acting_chat_user(identity) {
            Some(actor) if actor.system == system && &actor.user == chat_user => {}
            Some(_) => return Err(denied("a chat user unlinks only themselves")),
            None if identity.is_operator() && !identity.is_delegated() => {}
            None => return Err(denied("only an operator or the linked user unlinks")),
        }
        if self.links.unlink(system, chat_user).await? {
            Ok(())
        } else {
            Err(CoreError::ChatLinkNotFound)
        }
    }

    /// The operator a chat user stands for right now: linked, and still holding
    /// the operator role.
    pub async fn resolve_acting<D: OperatorDirectory>(
        &self,
        directory: &D,
        system: ChatSystem,
        chat_user: &ChatUserId,
    ) -> Result<OperatorSubject, CoreError> {
        let subject = self
            .links
            .subject_of(system, chat_user)
            .await?
            .ok_or(CoreError::ChatAccountNotLinked)?;
        if !directory.is_operator(&subject).await? {
            return Err(CoreError::ChatAccountNotLinked);
        }
        Ok(subject)
    }
}

pub fn acting_roles() -> Vec<String> {
    vec![OPERATOR_ROLE.to_string()]
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use autharie_auth::{Actor, Client, ONCALL_BOT_ROLE, User};

    use super::*;

    type StoredCode = (LinkCodeHash, ChatUserId, DateTime<Utc>, bool);

    #[derive(Default)]
    struct Fake {
        codes: Mutex<Vec<StoredCode>>,
        links: Mutex<Vec<(ChatUserId, OperatorSubject)>>,
    }

    impl ChatLinkRepository for Fake {
        async fn create_code(
            &self,
            _: ChatSystem,
            chat_user: &ChatUserId,
            code_hash: LinkCodeHash,
            expires_at: DateTime<Utc>,
        ) -> Result<(), CoreError> {
            self.codes
                .lock()
                .unwrap()
                .push((code_hash, chat_user.clone(), expires_at, false));
            Ok(())
        }

        async fn consume_code(
            &self,
            code_hash: LinkCodeHash,
            now: DateTime<Utc>,
        ) -> Result<Option<(ChatSystem, ChatUserId)>, CoreError> {
            let mut codes = self.codes.lock().unwrap();
            let found = codes.iter_mut().find(|(hash, _, expires_at, used)| {
                *hash == code_hash && !used && *expires_at > now
            });
            Ok(found.map(|entry| {
                entry.3 = true;
                (ChatSystem::Discord, entry.1.clone())
            }))
        }

        async fn link(
            &self,
            _: ChatSystem,
            chat_user: &ChatUserId,
            subject: &OperatorSubject,
            _: DateTime<Utc>,
        ) -> Result<(), CoreError> {
            let mut links = self.links.lock().unwrap();
            links.retain(|(user, held)| user != chat_user && held != subject);
            links.push((chat_user.clone(), subject.clone()));
            Ok(())
        }

        async fn subject_of(
            &self,
            _: ChatSystem,
            chat_user: &ChatUserId,
        ) -> Result<Option<OperatorSubject>, CoreError> {
            let links = self.links.lock().unwrap();
            Ok(links
                .iter()
                .find(|(user, _)| user == chat_user)
                .map(|(_, subject)| subject.clone()))
        }

        async fn unlink(&self, _: ChatSystem, chat_user: &ChatUserId) -> Result<bool, CoreError> {
            let mut links = self.links.lock().unwrap();
            let before = links.len();
            links.retain(|(user, _)| user != chat_user);
            Ok(links.len() != before)
        }
    }

    struct Directory(Result<bool, ()>);

    impl OperatorDirectory for Directory {
        async fn is_operator(&self, _: &OperatorSubject) -> Result<bool, CoreError> {
            self.0.map_err(|()| CoreError::IdentityProviderUnavailable {
                reason: "down".to_string(),
            })
        }
    }

    fn user(roles: &[&str], act: Option<Actor>) -> Identity {
        Identity::User(User {
            id: "op-1".to_string(),
            username: "someone".to_string(),
            email: None,
            name: None,
            roles: roles.iter().map(|r| r.to_string()).collect(),
            scopes: Vec::new(),
            act,
        })
    }

    fn operator() -> Identity {
        user(&[OPERATOR_ROLE], None)
    }

    fn bot() -> Identity {
        Identity::Client(Client {
            id: "bot".to_string(),
            client_id: "autharie-oncall-bot".to_string(),
            roles: vec![ONCALL_BOT_ROLE.to_string()],
            scopes: Vec::new(),
            act: None,
        })
    }

    fn acting_for(id: &str) -> Identity {
        Identity::User(User {
            id: "op-1".to_string(),
            username: format!("discord:{id}"),
            email: None,
            name: None,
            roles: acting_roles(),
            scopes: Vec::new(),
            act: Some(Actor {
                sub: None,
                client_id: Some("autharie-oncall-bot".to_string()),
            }),
        })
    }

    fn chat(id: &str) -> ChatUserId {
        ChatUserId::try_from(id).unwrap()
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2027-01-01T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn a_snowflake_is_one_to_twenty_digits() {
        assert!(ChatUserId::try_from("1").is_ok());
        assert!(ChatUserId::try_from("12345678901234567890").is_ok());
        assert!(ChatUserId::try_from("").is_err());
        assert!(ChatUserId::try_from("123456789012345678901").is_err());
        assert!(ChatUserId::try_from("12a").is_err());
        assert!(ChatUserId::try_from("-1").is_err());
        assert!(ChatUserId::try_from("１２").is_err());
    }

    #[test]
    fn an_acting_header_is_discord_and_a_snowflake() {
        let actor = ChatActor::try_from("discord:42").unwrap();

        assert_eq!(actor.system, ChatSystem::Discord);
        assert_eq!(actor.to_string(), "discord:42");
        assert!(ChatActor::try_from("slack:42").is_err());
        assert!(ChatActor::try_from("discord:").is_err());
        assert!(ChatActor::try_from("discord:4 2").is_err());
        assert!(ChatActor::try_from("42").is_err());
    }

    #[test]
    fn the_chat_system_is_written_in_lowercase() {
        assert_eq!(
            serde_json::to_string(&ChatSystem::Discord).unwrap(),
            "\"discord\""
        );
        assert_eq!(
            ChatSystem::try_from("discord").unwrap(),
            ChatSystem::Discord
        );
        assert!(ChatSystem::try_from("Discord").is_err());
    }

    #[test]
    fn a_subject_is_a_plain_identifier() {
        assert!(OperatorSubject::try_from("0c1f-AB_9").is_ok());
        assert!(OperatorSubject::try_from("").is_err());
        assert!(OperatorSubject::try_from("a/b").is_err());
        assert!(OperatorSubject::try_from("a b").is_err());
    }

    #[test]
    fn a_code_is_forty_three_url_safe_characters_and_never_repeats() {
        let first = LinkCode::generate().unwrap();
        let second = LinkCode::generate().unwrap();

        assert_eq!(first.expose().len(), 43);
        assert!(
            first
                .expose()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_ne!(first, second);
        assert_eq!(LinkCode::parse(first.expose()).unwrap(), first);
        assert!(LinkCode::parse("short").is_err());
        assert!(LinkCode::parse(&"!".repeat(43)).is_err());
    }

    #[test]
    fn a_code_hashes_to_a_stable_digest_that_is_not_the_code() {
        let code = LinkCode::generate().unwrap();

        assert_eq!(code.hash(), code.hash());
        assert_ne!(code.hash().as_bytes(), code.expose().as_bytes());
        assert_eq!(
            LinkCodeHash::from_bytes(code.hash().as_bytes()),
            Some(code.hash())
        );
        assert!(!format!("{code:?}").contains(code.expose()));
    }

    #[tokio::test]
    async fn only_the_bot_starts_a_link() {
        let service = ChatLinkServiceImpl::new(Fake::default());

        assert!(matches!(
            service.start_link(&operator(), &chat("1"), now()).await,
            Err(CoreError::PermissionDenied { .. })
        ));
        assert!(service.start_link(&bot(), &chat("1"), now()).await.is_ok());
    }

    #[tokio::test]
    async fn a_code_lasts_ten_minutes() {
        let service = ChatLinkServiceImpl::new(Fake::default());

        let (_, expires_at) = service.start_link(&bot(), &chat("1"), now()).await.unwrap();

        assert_eq!(expires_at, now() + Duration::minutes(10));
    }

    #[tokio::test]
    async fn an_operator_confirms_and_the_chat_user_is_linked() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let (code, _) = service.start_link(&bot(), &chat("7"), now()).await.unwrap();

        service
            .confirm_link(&operator(), &code, now())
            .await
            .unwrap();

        let directory = Directory(Ok(true));
        let subject = service
            .resolve_acting(&directory, ChatSystem::Discord, &chat("7"))
            .await
            .unwrap();
        assert_eq!(subject.as_str(), "op-1");
    }

    #[tokio::test]
    async fn a_code_works_once() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let (code, _) = service.start_link(&bot(), &chat("7"), now()).await.unwrap();

        service
            .confirm_link(&operator(), &code, now())
            .await
            .unwrap();

        assert!(matches!(
            service.confirm_link(&operator(), &code, now()).await,
            Err(CoreError::InvalidChatLink { .. })
        ));
    }

    #[tokio::test]
    async fn an_expired_code_is_refused() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let (code, _) = service.start_link(&bot(), &chat("7"), now()).await.unwrap();

        let later = now() + Duration::minutes(10);

        assert!(matches!(
            service.confirm_link(&operator(), &code, later).await,
            Err(CoreError::InvalidChatLink { .. })
        ));
    }

    #[tokio::test]
    async fn an_unknown_code_is_refused() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let code = LinkCode::generate().unwrap();

        assert!(matches!(
            service.confirm_link(&operator(), &code, now()).await,
            Err(CoreError::InvalidChatLink { .. })
        ));
    }

    #[tokio::test]
    async fn confirming_is_refused_to_everyone_but_a_plain_operator_and_keeps_the_code() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let (code, _) = service.start_link(&bot(), &chat("7"), now()).await.unwrap();
        let delegated = user(
            &[OPERATOR_ROLE],
            Some(Actor {
                sub: Some("agent".to_string()),
                client_id: None,
            }),
        );

        for refused in [delegated, user(&[], None), bot(), acting_for("7")] {
            assert!(matches!(
                service.confirm_link(&refused, &code, now()).await,
                Err(CoreError::PermissionDenied { .. })
            ));
        }
        assert!(
            service
                .confirm_link(&operator(), &code, now())
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn linking_again_replaces_and_a_subject_holds_one_chat_user() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let directory = Directory(Ok(true));
        for chat_user in ["1", "2"] {
            let (code, _) = service
                .start_link(&bot(), &chat(chat_user), now())
                .await
                .unwrap();
            service
                .confirm_link(&operator(), &code, now())
                .await
                .unwrap();
        }

        assert!(matches!(
            service
                .resolve_acting(&directory, ChatSystem::Discord, &chat("1"))
                .await,
            Err(CoreError::ChatAccountNotLinked)
        ));
        assert!(
            service
                .resolve_acting(&directory, ChatSystem::Discord, &chat("2"))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn an_unknown_link_is_not_linked() {
        let service = ChatLinkServiceImpl::new(Fake::default());

        assert!(matches!(
            service
                .resolve_acting(&Directory(Ok(true)), ChatSystem::Discord, &chat("9"))
                .await,
            Err(CoreError::ChatAccountNotLinked)
        ));
    }

    #[tokio::test]
    async fn someone_who_lost_the_role_is_refused() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let (code, _) = service.start_link(&bot(), &chat("7"), now()).await.unwrap();
        service
            .confirm_link(&operator(), &code, now())
            .await
            .unwrap();

        assert!(matches!(
            service
                .resolve_acting(&Directory(Ok(false)), ChatSystem::Discord, &chat("7"))
                .await,
            Err(CoreError::ChatAccountNotLinked)
        ));
    }

    #[tokio::test]
    async fn a_directory_that_fails_refuses_with_its_error() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let (code, _) = service.start_link(&bot(), &chat("7"), now()).await.unwrap();
        service
            .confirm_link(&operator(), &code, now())
            .await
            .unwrap();

        assert!(matches!(
            service
                .resolve_acting(&Directory(Err(())), ChatSystem::Discord, &chat("7"))
                .await,
            Err(CoreError::IdentityProviderUnavailable { .. })
        ));
    }

    #[tokio::test]
    async fn the_bot_unlinks_only_the_user_it_acts_for() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let (code, _) = service.start_link(&bot(), &chat("7"), now()).await.unwrap();
        service
            .confirm_link(&operator(), &code, now())
            .await
            .unwrap();

        assert!(matches!(
            service
                .unlink(&acting_for("8"), ChatSystem::Discord, &chat("7"))
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
        assert!(
            service
                .unlink(&acting_for("7"), ChatSystem::Discord, &chat("7"))
                .await
                .is_ok()
        );
        assert!(matches!(
            service
                .unlink(&acting_for("7"), ChatSystem::Discord, &chat("7"))
                .await,
            Err(CoreError::ChatLinkNotFound)
        ));
    }

    #[tokio::test]
    async fn an_operator_unlinks_anyone_and_a_stranger_nobody() {
        let service = ChatLinkServiceImpl::new(Fake::default());
        let (code, _) = service.start_link(&bot(), &chat("7"), now()).await.unwrap();
        service
            .confirm_link(&operator(), &code, now())
            .await
            .unwrap();

        assert!(matches!(
            service
                .unlink(&user(&[], None), ChatSystem::Discord, &chat("7"))
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
        assert!(matches!(
            service
                .unlink(&bot(), ChatSystem::Discord, &chat("7"))
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
        assert!(
            service
                .unlink(&operator(), ChatSystem::Discord, &chat("7"))
                .await
                .is_ok()
        );
    }
}
