//! The signed OVH client, shared by the DNS and the cluster adapters.
//!
//! Nothing in this repository signs a request the way OVH wants one signed
//! before this: `$1$` followed by the hex SHA1 of
//! `AS+CK+METHOD+URL+BODY+TIMESTAMP`, where `AS` is the application secret and
//! `CK` the consumer key, both held only here. The timestamp has to agree with
//! OVH's own clock within a few seconds or every call is refused as expired,
//! which is what `GET /auth/time` is for -- asked once per operation, not
//! cached, because a process running for days should not trust a clock delta
//! it measured on the first call it ever made.

use autharie_domain::dataplane::credential::SecretString;
use autharie_telemetry::{Peer, TracedSend};
use reqwest::{Client, Method, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::time::Duration;

/// Bounded, the same as every other adapter here: a provider that has not
/// answered in this long is not busy, and a wrong endpoint should say so in
/// seconds rather than look like a slow network.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum OvhError {
    #[error("the HTTP client could not be built: {0}")]
    Client(String),

    #[error("ovh could not be reached: {0}")]
    Transport(String),

    #[error("ovh clock could not be read: {0}")]
    Clock(String),

    #[error("ovh answered {status}: {body}")]
    Status { status: StatusCode, body: String },

    #[error("ovh answered with something that could not be read: {0}")]
    Decode(String),
}

impl OvhError {
    pub(crate) fn is_not_found(&self) -> bool {
        matches!(self, Self::Status { status, .. } if *status == StatusCode::NOT_FOUND)
    }

    pub(crate) fn is_transient(&self) -> bool {
        match self {
            Self::Status { status, .. } => status.is_server_error(),
            Self::Transport(_) | Self::Clock(_) => true,
            Self::Client(_) | Self::Decode(_) => false,
        }
    }
}

pub(crate) struct OvhClient {
    http: Client,
    endpoint: String,
    application_key: String,
    application_secret: SecretString,
    consumer_key: SecretString,
}

impl OvhClient {
    pub(crate) fn new(
        endpoint: &str,
        application_key: &str,
        application_secret: SecretString,
        consumer_key: SecretString,
    ) -> Result<Self, OvhError> {
        let http = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| OvhError::Client(error.to_string()))?;

        Ok(Self {
            http,
            endpoint: endpoint.trim_end_matches('/').to_string(),
            application_key: application_key.to_string(),
            application_secret,
            consumer_key,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.endpoint)
    }

    /// OVH's own clock, asked fresh for every operation.
    ///
    /// Unauthenticated -- the one call here that carries no signature, because
    /// the signature needs this to be right first.
    async fn synced_timestamp(&self) -> Result<i64, OvhError> {
        let response = self
            .http
            .get(self.url("auth/time"))
            .send_traced(Peer::External)
            .await
            .map_err(|error| OvhError::Clock(error.to_string()))?;

        if !response.status().is_success() {
            return Err(OvhError::Clock(format!(
                "auth/time answered {}",
                response.status()
            )));
        }

        response
            .text()
            .await
            .ok()
            .and_then(|body| body.trim().parse::<i64>().ok())
            .ok_or_else(|| {
                OvhError::Decode("auth/time did not answer with a timestamp".to_string())
            })
    }

    pub(crate) fn signature(&self, method: &str, url: &str, body: &str, timestamp: i64) -> String {
        let input = format!(
            "{}+{}+{method}+{url}+{body}+{timestamp}",
            self.application_secret.expose(),
            self.consumer_key.expose(),
        );

        let mut hasher = Sha1::new();
        hasher.update(input.as_bytes());
        let digest = hasher.finalize();

        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        format!("$1${hex}")
    }

    /// One signed call. `body` is serialised exactly once and the same bytes
    /// are what gets signed and what gets sent -- OVH rejects a signature
    /// computed over anything else, byte for byte.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        timeout: Option<Duration>,
    ) -> Result<Response, OvhError> {
        let url = self.url(path);
        let timestamp = self.synced_timestamp().await?;
        let body_bytes = body
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|error| OvhError::Decode(error.to_string()))?;
        let body_str = body_bytes
            .as_deref()
            .map(String::from_utf8_lossy)
            .unwrap_or_default();

        let signature = self.signature(method.as_str(), &url, &body_str, timestamp);

        let mut request = self
            .http
            .request(method, &url)
            .header("X-Ovh-Application", &self.application_key)
            .header("X-Ovh-Consumer", self.consumer_key.expose())
            .header("X-Ovh-Timestamp", timestamp.to_string())
            .header("X-Ovh-Signature", signature);

        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        if let Some(bytes) = body_bytes {
            request = request
                .header("Content-Type", "application/json")
                .body(bytes);
        }

        let response = request
            .send_traced(Peer::External)
            .await
            .map_err(|error| OvhError::Transport(error.to_string()))?;

        if response.status().is_success() {
            return Ok(response);
        }

        Err(Self::refusal(response).await)
    }

    async fn refusal(response: Response) -> OvhError {
        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "<unreadable body>".to_string());

        OvhError::Status { status, body }
    }

    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, OvhError> {
        decode(self.send(Method::GET, path, None, None).await?).await
    }

    pub(crate) async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T, OvhError> {
        decode(self.send(Method::POST, path, body, None).await?).await
    }

    /// A POST OVH is known to take longer than `REQUEST_TIMEOUT` to answer,
    /// such as creating a cluster.
    pub(crate) async fn post_within<T: DeserializeOwned>(
        &self,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<T, OvhError> {
        decode(self.send(Method::POST, path, body, Some(timeout)).await?).await
    }

    pub(crate) async fn post_empty(
        &self,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(), OvhError> {
        self.send(Method::POST, path, body, None).await.map(drop)
    }

    pub(crate) async fn delete(&self, path: &str) -> Result<(), OvhError> {
        self.send(Method::DELETE, path, None, None).await.map(drop)
    }
}

async fn decode<T: DeserializeOwned>(response: Response) -> Result<T, OvhError> {
    response
        .json()
        .await
        .map_err(|error| OvhError::Decode(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::Method::{GET, POST};
    use httpmock::MockServer;
    use serde_json::json;

    fn client(endpoint: &str) -> OvhClient {
        OvhClient::new(
            endpoint,
            "ak",
            SecretString::new("as"),
            SecretString::new("ck"),
        )
        .expect("client builds")
    }

    /// @spec-ovhdev-8
    #[test]
    fn the_signature_of_a_fixed_call_is_the_precomputed_one() {
        let client = client("https://eu.api.ovh.com/1.0");

        assert_eq!(
            client.signature("GET", "https://eu.api.ovh.com/1.0/me", "", 1_700_000_000),
            "$1$212ae9d571c1dbc085f3630b6c2b68d5b3fdc482"
        );
        assert_eq!(
            client.signature(
                "POST",
                "https://eu.api.ovh.com/1.0/cloud/project/p/kube",
                r#"{"name":"x"}"#,
                1_700_000_000
            ),
            "$1$5ceaf0a1e55ffd1bd151c6f97b20e6ae7abf487f"
        );
    }

    /// @spec-ovhdev-8
    #[tokio::test]
    async fn a_call_sends_the_signature_of_the_url_body_and_timestamp_it_made() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/auth/time");
            then.status(200).body("1700000000");
        });
        let client = client(&server.base_url());
        let url = format!("{}/cloud/project/p/kube", server.base_url());
        let signature = client.signature("POST", &url, r#"{"name":"x"}"#, 1_700_000_000);
        let create = server.mock(|when, then| {
            when.method(POST)
                .path("/cloud/project/p/kube")
                .header("X-Ovh-Application", "ak")
                .header("X-Ovh-Consumer", "ck")
                .header("X-Ovh-Timestamp", "1700000000")
                .header("X-Ovh-Signature", signature)
                .body(r#"{"name":"x"}"#);
            then.status(200).json_body(json!({}));
        });

        client
            .post_empty("cloud/project/p/kube", Some(&json!({"name": "x"})))
            .await
            .expect("signed call accepted");

        create.assert();
    }

    #[tokio::test]
    async fn a_slow_post_is_cut_at_its_own_timeout_and_counts_as_transient() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/auth/time");
            then.status(200).body("1700000000");
        });
        server.mock(|when, then| {
            when.method(POST).path("/slow");
            then.status(200)
                .json_body(json!({}))
                .delay(Duration::from_millis(500));
        });
        let client = client(&server.base_url());

        let cut = client
            .post_within::<Value>("slow", None, Duration::from_millis(50))
            .await
            .expect_err("cut");
        let waited = client
            .post_within::<Value>("slow", None, Duration::from_secs(5))
            .await;

        assert!(matches!(cut, OvhError::Transport(_)) && cut.is_transient());
        assert!(waited.is_ok());
    }

    #[tokio::test]
    async fn a_404_a_server_error_and_a_refusal_are_told_apart() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/auth/time");
            then.status(200).body("1700000000");
        });
        server.mock(|when, then| {
            when.method(GET).path("/gone");
            then.status(404).body("nope");
        });
        server.mock(|when, then| {
            when.method(GET).path("/down");
            then.status(503);
        });
        server.mock(|when, then| {
            when.method(GET).path("/denied");
            then.status(403).body("no rights");
        });
        let client = client(&server.base_url());

        let gone = client.get::<Value>("gone").await.expect_err("404");
        let down = client.get::<Value>("down").await.expect_err("503");
        let denied = client.get::<Value>("denied").await.expect_err("403");

        assert!(gone.is_not_found() && !gone.is_transient());
        assert!(down.is_transient() && !down.is_not_found());
        assert!(!denied.is_transient() && !denied.is_not_found());
        assert!(denied.to_string().contains("403") && denied.to_string().contains("no rights"));
    }
}
