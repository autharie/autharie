//! Posts signal notifications to a Discord webhook.
//!
//! The webhook URL carries its token in the path, so requests go out without
//! the traced client: its span records `url.path`, which would ship the token
//! to the telemetry backend.

use std::time::Duration;

use autharie_core::signals::notification::{DeliveryFailure, SignalNotification, Transition};
use autharie_egress::{GuardedClient, Settings, read_capped};
use chrono::{DateTime, Utc};
use reqwest::{Method, Response, StatusCode, header::RETRY_AFTER};
use serde_json::{Value, json};
use url::Url;

use crate::{args::DiscordSignalsArgs, errors::ApiError};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_LIMIT: usize = 64 * 1024;
const CONTENT_LIMIT: usize = 2000;
const DEFAULT_USERNAME: &str = "Autharie";
const DEFAULT_RETRY: Duration = Duration::from_secs(5);
const ZERO_WIDTH_SPACE: char = '\u{200B}';

/// Who a paging signal mentions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mention {
    Here,
    Role(String),
}

impl Mention {
    fn from_role(role_id: Option<&str>) -> Result<Self, ApiError> {
        match role_id.map(str::trim).filter(|id| !id.is_empty()) {
            None => Ok(Self::Here),
            Some(id) if id.bytes().all(|byte| byte.is_ascii_digit()) => {
                Ok(Self::Role(id.to_string()))
            }
            Some(_) => Err(misconfigured(
                "DISCORD_SIGNALS_ROLE_ID must be the numeric id of a Discord role",
            )),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Here => "@here ".to_string(),
            Self::Role(id) => format!("<@&{id}> "),
        }
    }

    fn allowed(&self) -> Value {
        match self {
            Self::Here => json!({ "parse": ["everyone"] }),
            Self::Role(id) => json!({ "parse": [], "roles": [id] }),
        }
    }
}

pub struct DiscordNotifier {
    url: String,
    username: String,
    mention: Mention,
    client: GuardedClient,
}

impl std::fmt::Debug for DiscordNotifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordNotifier")
            .field("url", &format_args!("[redacted]"))
            .field("username", &self.username)
            .field("mention", &self.mention)
            .finish()
    }
}

fn misconfigured(reason: &str) -> ApiError {
    ApiError::InternalServerError {
        reason: reason.to_string(),
    }
}

impl DiscordNotifier {
    pub fn from_args(args: &DiscordSignalsArgs) -> Result<Option<Self>, ApiError> {
        let Some(url) = args
            .webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
        else {
            return Ok(None);
        };
        Url::parse(url)
            .ok()
            .filter(|parsed| parsed.scheme() == "https" && parsed.host_str().is_some())
            .ok_or_else(|| misconfigured("DISCORD_SIGNALS_WEBHOOK_URL must be an https URL"))?;
        let client = GuardedClient::new(Settings {
            connect_timeout: Duration::from_secs(5),
            timeout: Some(REQUEST_TIMEOUT),
        })
        .map_err(|_| misconfigured("the Discord client could not be built"))?;
        let mention = Mention::from_role(args.role_id.as_deref())?;
        Ok(Some(Self::with(client, url, &args.username, mention)))
    }

    pub fn with(client: GuardedClient, url: &str, username: &str, mention: Mention) -> Self {
        let username = match username.trim() {
            "" => DEFAULT_USERNAME,
            name => name,
        };
        Self {
            url: url.to_string(),
            username: username.to_string(),
            mention,
            client,
        }
    }

    pub fn body(&self, notification: &SignalNotification) -> Value {
        let allowed = if notification.pages() {
            self.mention.allowed()
        } else {
            json!({ "parse": [] })
        };
        json!({
            "username": self.username,
            "content": content(notification, &self.mention),
            "allowed_mentions": allowed,
        })
    }

    pub async fn deliver(&self, notification: &SignalNotification) -> Result<(), DeliveryFailure> {
        let body = serde_json::to_vec(&self.body(notification))
            .map_err(|_| DeliveryFailure::Failed("the message could not be encoded".to_string()))?;
        let response = self
            .client
            .request(Method::POST, &self.url)
            .map_err(|error| DeliveryFailure::Failed(error.to_string()))?
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| {
                DeliveryFailure::Failed(autharie_egress::EgressError::classify(&error).to_string())
            })?;
        outcome(response).await
    }
}

async fn outcome(response: Response) -> Result<(), DeliveryFailure> {
    let status = response.status();
    let header_wait = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(seconds);
    let body = read_capped(response, RESPONSE_LIMIT)
        .await
        .map_err(|error| DeliveryFailure::Failed(error.to_string()))?;

    if status.is_success() {
        return Ok(());
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        let body_wait = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|value| value.get("retry_after").and_then(Value::as_f64))
            .and_then(|wait| Duration::try_from_secs_f64(wait).ok());
        return Err(DeliveryFailure::RateLimited(
            body_wait.or(header_wait).unwrap_or(DEFAULT_RETRY),
        ));
    }
    Err(DeliveryFailure::Failed(format!(
        "the endpoint answered {}",
        status.as_u16()
    )))
}

fn seconds(value: &str) -> Option<Duration> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .and_then(|wait| Duration::try_from_secs_f64(wait).ok())
}

/// The message text. Everything that comes from the signal goes through
/// [`neutralise`]: a deployment name is chosen by a customer, and `@everyone`
/// in it must not reach the channel as a mention.
pub fn content(notification: &SignalNotification, mention: &Mention) -> String {
    let kind = notification.kind.as_str();
    let message = neutralise(&notification.message);
    let text = match (notification.transition, notification.closed_at) {
        (Transition::Opened, _) => {
            let ping = if notification.pages() {
                mention.text()
            } else {
                String::new()
            };
            format!(
                "{ping}🔴 OPEN · {kind} · {message} · since {}",
                notification.opened_at.format("%Y-%m-%d %H:%M UTC")
            )
        }
        (Transition::Closed, closed_at) => format!(
            "✅ CLOSED · {kind} · {message} · open for {}",
            duration(notification.opened_at, closed_at)
        ),
    };
    truncate(text)
}

fn neutralise(text: &str) -> String {
    text.replace('@', &format!("@{ZERO_WIDTH_SPACE}"))
}

fn duration(opened_at: DateTime<Utc>, closed_at: Option<DateTime<Utc>>) -> String {
    let Some(closed_at) = closed_at else {
        return "an unknown time".to_string();
    };
    let seconds = (closed_at - opened_at).num_seconds().max(0);
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, minutes) => format!("{minutes}m"),
        (0, hours, minutes) => format!("{hours}h{minutes:02}m"),
        (days, hours, _) => format!("{days}d{hours:02}h"),
    }
}

fn truncate(text: String) -> String {
    if text.chars().count() <= CONTENT_LIMIT {
        return text;
    }
    let mut cut: String = text.chars().take(CONTENT_LIMIT - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use autharie_core::signals::{
        SignalKind,
        notification::{SignalNotificationId, Transition},
    };
    use autharie_egress::Policy;
    use axum::{
        Router,
        extract::State,
        http::{HeaderMap, HeaderValue},
        response::IntoResponse,
        routing::post,
    };
    use tokio::net::TcpListener;
    use uuid::Uuid;

    use super::*;

    const TOKEN: &str = "webhook-token-do-not-print";

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
    }

    fn notification(kind: SignalKind, transition: Transition, message: &str) -> SignalNotification {
        SignalNotification {
            id: SignalNotificationId(Uuid::new_v4()),
            transition,
            attempts: 0,
            kind,
            message: message.to_string(),
            opened_at: at(0),
            closed_at: (transition == Transition::Closed).then(|| at(5 * 3600 + 22 * 60)),
        }
    }

    fn notifier(url: &str) -> DiscordNotifier {
        let client = GuardedClient::with(
            autharie_egress::SystemLookup,
            Policy::local_testing(),
            Settings::default(),
        )
        .unwrap();
        DiscordNotifier::with(client, url, "Autharie staging", Mention::Here)
    }

    fn args(url: Option<&str>) -> DiscordSignalsArgs {
        DiscordSignalsArgs {
            webhook_url: url.map(str::to_string),
            username: String::new(),
            role_id: None,
        }
    }

    type Seen = Arc<Mutex<Vec<Value>>>;

    async fn endpoint(
        status: u16,
        headers: &'static [(&'static str, &'static str)],
        answer: &'static str,
    ) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let app = Router::new()
            .route(
                &format!("/api/webhooks/1/{TOKEN}"),
                post(
                    move |State(seen): State<Seen>, body: axum::body::Bytes| async move {
                        seen.lock()
                            .unwrap()
                            .push(serde_json::from_slice(&body).unwrap());
                        let mut map = HeaderMap::new();
                        for (name, value) in headers {
                            map.insert(*name, HeaderValue::from_static(value));
                        }
                        (
                            axum::http::StatusCode::from_u16(status).unwrap(),
                            map,
                            answer,
                        )
                            .into_response()
                    },
                ),
            )
            .with_state(Arc::clone(&seen));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/webhooks/1/{TOKEN}",
            listener.local_addr().unwrap()
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    #[test]
    fn no_url_means_no_notifier() {
        assert!(DiscordNotifier::from_args(&args(None)).unwrap().is_none());
        assert!(
            DiscordNotifier::from_args(&args(Some("  ")))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_url_must_be_https() {
        for url in [
            "http://discord.test/hook",
            "discord.test/hook",
            "ftp://discord.test",
        ] {
            assert!(
                DiscordNotifier::from_args(&args(Some(url))).is_err(),
                "{url}"
            );
        }
        let built = DiscordNotifier::from_args(&args(Some("https://discord.test/hook")))
            .unwrap()
            .unwrap();
        assert_eq!(built.username, "Autharie");
    }

    #[test]
    fn the_url_is_never_printed() {
        let url = format!("https://discord.test/api/webhooks/1/{TOKEN}");
        let built = DiscordNotifier::from_args(&args(Some(&url)))
            .unwrap()
            .unwrap();

        assert!(!format!("{built:?}").contains(TOKEN));
        assert!(!format!("{:?}", args(Some(&url))).contains(TOKEN));
    }

    /// @spec-dhalert-3
    #[test]
    fn an_outage_opening_pings_here() {
        let body = notifier("https://discord.test/hook").body(&notification(
            SignalKind::DeploymentUnreachable,
            Transition::Opened,
            "Deployment demo at demo.autharie.eu did not respond to health check",
        ));

        assert_eq!(
            body["content"],
            "@here 🔴 OPEN · deployment.unreachable · Deployment demo at demo.autharie.eu did not respond to health check · since 2027-01-15 08:00 UTC"
        );
        assert_eq!(body["allowed_mentions"]["parse"], json!(["everyone"]));
        assert_eq!(body["username"], "Autharie staging");
    }

    /// @spec-dhalert-17
    #[test]
    fn an_outage_opening_pings_the_configured_role_and_no_other() {
        let mut notifier = notifier("https://discord.test/hook");
        notifier.mention = Mention::from_role(Some(" 1234567890123456789 ")).unwrap();

        let body = notifier.body(&notification(
            SignalKind::DataplaneHeartbeatStale,
            Transition::Opened,
            "Data plane <@&42> is silent",
        ));

        let content = body["content"].as_str().unwrap();
        assert!(content.starts_with("<@&1234567890123456789> 🔴 OPEN"));
        assert!(!content.contains("@here"));
        assert!(!content.contains("<@&42>"));
        assert_eq!(
            body["allowed_mentions"],
            json!({ "parse": [], "roles": ["1234567890123456789"] })
        );
    }

    #[test]
    fn a_configured_role_is_not_pinged_by_a_close() {
        let mut notifier = notifier("https://discord.test/hook");
        notifier.mention = Mention::Role("1".to_string());

        let body = notifier.body(&notification(
            SignalKind::DataplaneHeartbeatStale,
            Transition::Closed,
            "Data plane is back",
        ));

        assert!(!body["content"].as_str().unwrap().contains("<@&1>"));
        assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));
    }

    #[test]
    fn the_role_is_a_numeric_id_or_nothing() {
        assert_eq!(Mention::from_role(None).unwrap(), Mention::Here);
        assert_eq!(Mention::from_role(Some(" ")).unwrap(), Mention::Here);
        for role in ["@astreinte", "<@&123>", "1.0e18"] {
            assert!(Mention::from_role(Some(role)).is_err(), "{role}");
        }
    }

    /// @spec-dhalert-4
    #[test]
    fn a_failed_backup_pings_nobody() {
        let body = notifier("https://discord.test/hook").body(&notification(
            SignalKind::BackupFailed,
            Transition::Opened,
            "Backup of demo failed",
        ));

        assert!(!body["content"].as_str().unwrap().contains("@here"));
        assert_eq!(body["allowed_mentions"]["parse"], json!([]));
    }

    #[test]
    fn a_close_says_how_long_it_lasted_and_pings_nobody() {
        let body = notifier("https://discord.test/hook").body(&notification(
            SignalKind::DeploymentUnreachable,
            Transition::Closed,
            "Deployment demo did not respond",
        ));

        assert_eq!(
            body["content"],
            "✅ CLOSED · deployment.unreachable · Deployment demo did not respond · open for 5h22m"
        );
        assert_eq!(body["allowed_mentions"]["parse"], json!([]));
    }

    /// @spec-dhalert-5
    #[test]
    fn customer_text_cannot_mention_anyone() {
        let content = content(
            &notification(
                SignalKind::DeploymentUnreachable,
                Transition::Opened,
                "Deployment @everyone at @here.example did not respond",
            ),
            &Mention::Here,
        );

        assert!(content.starts_with("@here "));
        assert!(!content["@here ".len()..].contains("@everyone"));
        assert!(!content["@here ".len()..].contains("@here"));
    }

    #[test]
    fn a_long_message_fits_in_one_discord_message() {
        let content = content(
            &notification(
                SignalKind::ActionStuck,
                Transition::Opened,
                &"x".repeat(5000),
            ),
            &Mention::Here,
        );

        assert_eq!(content.chars().count(), CONTENT_LIMIT);
        assert!(content.ends_with('…'));
    }

    #[test]
    fn durations_read_at_a_glance() {
        assert_eq!(duration(at(0), Some(at(42))), "42s");
        assert_eq!(duration(at(0), Some(at(180))), "3m");
        assert_eq!(duration(at(0), Some(at(3 * 86_400 + 4 * 3600))), "3d04h");
        assert_eq!(duration(at(0), None), "an unknown time");
    }

    #[tokio::test]
    async fn a_delivery_posts_the_body() {
        let (url, seen) = endpoint(204, &[], "").await;

        notifier(&url)
            .deliver(&notification(
                SignalKind::BackupFailed,
                Transition::Opened,
                "Backup of demo failed",
            ))
            .await
            .unwrap();

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["allowed_mentions"]["parse"], json!([]));
    }

    /// @spec-dhalert-7
    #[tokio::test]
    async fn a_rate_limit_carries_how_long_to_wait() {
        let (url, _) = endpoint(429, &[("retry-after", "1")], r#"{"retry_after": 2.0}"#).await;

        let failure = notifier(&url)
            .deliver(&notification(
                SignalKind::BackupFailed,
                Transition::Opened,
                "x",
            ))
            .await
            .unwrap_err();

        assert_eq!(
            failure,
            DeliveryFailure::RateLimited(Duration::from_secs(2))
        );
    }

    /// @spec-dhalert-9
    #[tokio::test]
    async fn a_rejection_does_not_repeat_the_url() {
        let (url, _) = endpoint(404, &[], r#"{"message": "Unknown Webhook"}"#).await;

        let failure = notifier(&url)
            .deliver(&notification(
                SignalKind::BackupFailed,
                Transition::Opened,
                "x",
            ))
            .await
            .unwrap_err();

        assert_eq!(
            failure,
            DeliveryFailure::Failed("the endpoint answered 404".to_string())
        );
        assert!(!failure.to_string().contains(TOKEN));
    }

    #[tokio::test]
    async fn an_unreachable_endpoint_does_not_repeat_the_url() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/webhooks/1/{TOKEN}",
            listener.local_addr().unwrap()
        );
        drop(listener);

        let failure = notifier(&url)
            .deliver(&notification(
                SignalKind::BackupFailed,
                Transition::Opened,
                "x",
            ))
            .await
            .unwrap_err();

        assert!(!failure.to_string().contains(TOKEN));
    }
}
