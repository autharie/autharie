use autharie_telemetry::{Peer, TracedSend};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use autharie_egress::{EgressError, GuardedClient, Settings, read_capped};
use hmac::{Hmac, Mac};
use reqwest::Method;
use sha2::Sha256;
use url::Url;
use uuid::Uuid;

use crate::{args::SupportArgs, errors::ApiError};

pub const EVENT_HEADER: &str = "X-Autharie-Event";
pub const DELIVERY_HEADER: &str = "X-Autharie-Delivery";
pub const SIGNATURE_HEADER: &str = "X-Autharie-Signature";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_LIMIT: usize = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error(transparent)]
    Egress(#[from] EgressError),
    #[error("the endpoint answered {0}")]
    Rejected(u16),
}

pub struct SupportRuntime {
    url: String,
    secret: String,
    client: GuardedClient,
}

impl std::fmt::Debug for SupportRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupportRuntime")
            .field("url", &self.url)
            .field("secret", &format_args!("[redacted]"))
            .finish()
    }
}

fn misconfigured(reason: String) -> ApiError {
    ApiError::InternalServerError { reason }
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

impl SupportRuntime {
    pub fn from_args(args: &SupportArgs) -> Result<Option<Self>, ApiError> {
        let Some(url) = non_blank(args.webhook_url.as_deref()) else {
            return Ok(None);
        };
        let secret = non_blank(args.webhook_secret.as_deref()).ok_or_else(|| {
            misconfigured("SUPPORT_WEBHOOK_URL is set but SUPPORT_WEBHOOK_SECRET is not".into())
        })?;
        Url::parse(url)
            .ok()
            .filter(|parsed| parsed.scheme() == "https")
            .ok_or_else(|| misconfigured("SUPPORT_WEBHOOK_URL must be an https URL".into()))?;
        let client = GuardedClient::new(Settings {
            connect_timeout: Duration::from_secs(5),
            timeout: Some(REQUEST_TIMEOUT),
        })
        .map_err(|error| {
            misconfigured(format!("the support client could not be built: {error}"))
        })?;
        Ok(Some(Self::with(client, url, secret)))
    }

    pub fn with(client: GuardedClient, url: &str, secret: &str) -> Self {
        Self {
            url: url.to_string(),
            secret: secret.to_string(),
            client,
        }
    }

    /// Sends one event. `delivery` is the outbox id: it stays the same across
    /// retries so the receiver can deduplicate.
    pub async fn deliver(
        &self,
        event: &str,
        delivery: Uuid,
        body: &[u8],
    ) -> Result<(), DeliveryError> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let response = self
            .client
            .request(Method::POST, &self.url)?
            .header("Content-Type", "application/json")
            .header(EVENT_HEADER, event)
            .header(DELIVERY_HEADER, delivery.to_string())
            .header(SIGNATURE_HEADER, signature(&self.secret, timestamp, body))
            .body(body.to_vec())
            .send_traced(Peer::External)
            .await
            .map_err(|error| EgressError::classify(&error))?;
        let status = response.status();
        read_capped(response, RESPONSE_LIMIT).await?;
        if status.is_success() {
            Ok(())
        } else {
            Err(DeliveryError::Rejected(status.as_u16()))
        }
    }
}

/// `t=<unix seconds>,v1=<hex>` where `v1` is HMAC-SHA256 of `<t>.<body>`.
pub fn signature(secret: &str, timestamp: u64, body: &[u8]) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    format!(
        "t={timestamp},v1={}",
        hex::encode(mac.finalize().into_bytes())
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use autharie_egress::Policy;
    use axum::{Router, extract::State, http::HeaderMap, routing::post};
    use tokio::net::TcpListener;

    use super::*;

    const SECRET: &str = "shared-secret-do-not-print";

    fn args(url: Option<&str>, secret: Option<&str>) -> SupportArgs {
        SupportArgs {
            webhook_url: url.map(str::to_string),
            webhook_secret: secret.map(str::to_string),
        }
    }

    #[test]
    fn no_url_means_no_erp() {
        assert!(
            SupportRuntime::from_args(&args(None, None))
                .unwrap()
                .is_none()
        );
        assert!(
            SupportRuntime::from_args(&args(Some("  "), Some(SECRET)))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_url_needs_a_secret() {
        assert!(SupportRuntime::from_args(&args(Some("https://erp.test/hook"), None)).is_err());
        assert!(
            SupportRuntime::from_args(&args(Some("https://erp.test/hook"), Some(" "))).is_err()
        );
    }

    #[test]
    fn the_url_must_be_https() {
        for url in ["http://erp.test/hook", "erp.test/hook", "ftp://erp.test"] {
            assert!(
                SupportRuntime::from_args(&args(Some(url), Some(SECRET))).is_err(),
                "{url}"
            );
        }
        assert!(
            SupportRuntime::from_args(&args(Some("https://erp.test/hook"), Some(SECRET)))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn the_secret_is_never_printed() {
        let runtime = SupportRuntime::from_args(&args(Some("https://erp.test/hook"), Some(SECRET)))
            .unwrap()
            .unwrap();
        assert!(!format!("{runtime:?}").contains(SECRET));
        assert!(!format!("{:?}", args(None, Some(SECRET))).contains(SECRET));
    }

    #[test]
    fn the_signature_covers_the_time_and_the_body() {
        let value = signature(SECRET, 1_700_000_000, b"{}");
        assert_eq!(value, signature(SECRET, 1_700_000_000, b"{}"));
        assert!(value.starts_with("t=1700000000,v1="));
        assert_ne!(value, signature(SECRET, 1_700_000_001, b"{}"));
        assert_ne!(value, signature(SECRET, 1_700_000_000, b"{ }"));
        assert_ne!(value, signature("other", 1_700_000_000, b"{}"));
    }

    type Seen = Arc<Mutex<Vec<(HeaderMap, Vec<u8>)>>>;

    async fn endpoint(status: u16) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let app =
            Router::new()
                .route(
                    "/hook",
                    post(
                        move |State(seen): State<Seen>,
                              headers: HeaderMap,
                              body: axum::body::Bytes| async move {
                            seen.lock().unwrap().push((headers, body.to_vec()));
                            axum::http::StatusCode::from_u16(status).unwrap()
                        },
                    ),
                )
                .with_state(Arc::clone(&seen));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    fn runtime(url: &str) -> SupportRuntime {
        let client = GuardedClient::with(
            autharie_egress::SystemLookup,
            Policy::local_testing(),
            Settings::default(),
        )
        .unwrap();
        SupportRuntime::with(client, url, SECRET)
    }

    #[tokio::test]
    async fn a_delivery_is_signed_and_verifies_with_the_secret() {
        let (url, seen) = endpoint(204).await;
        let delivery = Uuid::new_v4();

        runtime(&url)
            .deliver("ticket.created", delivery, br#"{"id":"x"}"#)
            .await
            .unwrap();

        let seen = seen.lock().unwrap();
        let (headers, body) = &seen[0];
        assert_eq!(headers[EVENT_HEADER], "ticket.created");
        assert_eq!(headers[DELIVERY_HEADER], delivery.to_string());
        let header = headers[SIGNATURE_HEADER].to_str().unwrap();
        let timestamp: u64 = header
            .strip_prefix("t=")
            .and_then(|rest| rest.split(',').next())
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(header, signature(SECRET, timestamp, body));
    }

    #[tokio::test]
    async fn a_non_success_answer_is_a_failed_delivery() {
        let (url, _) = endpoint(500).await;
        let error = runtime(&url)
            .deliver("ticket.created", Uuid::new_v4(), b"{}")
            .await
            .unwrap_err();
        assert!(matches!(error, DeliveryError::Rejected(500)));
    }

    #[tokio::test]
    async fn a_retry_keeps_the_delivery_id() {
        let (url, seen) = endpoint(500).await;
        let delivery = Uuid::new_v4();
        let runtime = runtime(&url);
        for _ in 0..2 {
            let _ = runtime.deliver("message.created", delivery, b"{}").await;
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].0[DELIVERY_HEADER], seen[1].0[DELIVERY_HEADER]);
    }

    #[tokio::test]
    async fn a_private_address_is_refused_in_production() {
        let client = GuardedClient::new(Settings::default()).unwrap();
        let error = SupportRuntime::with(client, "https://127.0.0.1/hook", SECRET)
            .deliver("ticket.created", Uuid::new_v4(), b"{}")
            .await
            .unwrap_err();
        assert!(matches!(error, DeliveryError::Egress(ref e) if e.is_refusal()));
    }
}
