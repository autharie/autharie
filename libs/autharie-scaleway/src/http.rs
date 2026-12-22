use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use autharie_domain::dataplane::credential::{CredentialError, SecretString};
use autharie_telemetry::{Peer, TracedSend};
use reqwest::{
    Client, RequestBuilder, Response,
    header::{HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use tokio::time::sleep;
use tracing::debug;

use crate::{
    config::{PlatformAccount, ScalewayConfig},
    error::{ApiError, ScalewayError},
    models::{ServerType, ServerTypeList},
};

const ATTEMPTS: u32 = 4;
const SERVER_TYPES_PER_PAGE: usize = 100;
const AUTH_HEADER: HeaderName = HeaderName::from_static("x-auth-token");

pub(crate) struct Http {
    client: Client,
    base_url: String,
    retry_delay: Duration,
    /// Past this, a request that failed is not sent again: a provider that
    /// hangs must not make a caller wait several timeouts.
    retry_window: Duration,
}

impl Http {
    pub(crate) fn new(config: &ScalewayConfig) -> Result<Self, ScalewayError> {
        let client = Client::builder()
            .timeout(config.request_timeout)
            .connect_timeout(config.connect_timeout)
            .build()
            .map_err(|error| ScalewayError::Client(error.to_string()))?;

        Ok(Self {
            client,
            base_url: config.base_url.trim_end_matches('/').to_string(),
            retry_delay: config.retry_delay,
            retry_window: config.request_timeout,
        })
    }
}

#[derive(Deserialize)]
struct RawCredential {
    access_key: String,
    secret_key: String,
    project_id: String,
    #[serde(default)]
    organization_id: Option<String>,
}

pub(crate) struct Session<'a> {
    http: &'a Http,
    token: HeaderValue,
    pub(crate) access_key: String,
    pub(crate) project_id: String,
    pub(crate) organization_id: Option<String>,
}

impl<'a> Session<'a> {
    pub(crate) fn open(http: &'a Http, secret: &SecretString) -> Result<Self, CredentialError> {
        let raw: RawCredential =
            serde_json::from_str(secret.expose()).map_err(|_| CredentialError::Invalid)?;
        let secret_key = SecretString::new(raw.secret_key);
        let mut token =
            HeaderValue::from_str(secret_key.expose()).map_err(|_| CredentialError::Invalid)?;
        token.set_sensitive(true);

        if raw.access_key.is_empty() || raw.project_id.is_empty() {
            return Err(CredentialError::Invalid);
        }

        Ok(Self {
            http,
            token,
            access_key: raw.access_key,
            project_id: raw.project_id,
            organization_id: raw.organization_id.filter(|id| !id.is_empty()),
        })
    }

    pub(crate) fn platform(
        http: &'a Http,
        account: &PlatformAccount,
    ) -> Result<Self, CredentialError> {
        let mut token = HeaderValue::from_str(account.secret_key.expose())
            .map_err(|_| CredentialError::Invalid)?;
        token.set_sensitive(true);

        if account.project_id.is_empty() {
            return Err(CredentialError::Invalid);
        }

        Ok(Self {
            http,
            token,
            access_key: String::new(),
            project_id: account.project_id.clone(),
            organization_id: None,
        })
    }

    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, ApiError> {
        let response = self
            .execute(ApiError::is_transient, || {
                self.http.client.get(self.url(path)).query(query)
            })
            .await?;
        Self::decode(response).await
    }

    pub(crate) async fn get_text(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<String, ApiError> {
        self.execute(ApiError::is_transient, || {
            self.http.client.get(self.url(path)).query(query)
        })
        .await?
        .text()
        .await
        .map_err(|error| ApiError::Decode(error.without_url().to_string()))
    }

    pub(crate) async fn post<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ApiError> {
        let response = self
            .execute(ApiError::is_throttled, || {
                self.http.client.post(self.url(path)).json(body)
            })
            .await?;
        Self::decode(response).await
    }

    pub(crate) async fn patch<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, ApiError> {
        let response = self
            .execute(ApiError::is_throttled, || {
                self.http.client.patch(self.url(path)).json(body)
            })
            .await?;
        Self::decode(response).await
    }

    pub(crate) async fn delete(&self, path: &str, query: &[(&str, &str)]) -> Result<(), ApiError> {
        self.execute(ApiError::is_throttled, || {
            self.http.client.delete(self.url(path)).query(query)
        })
        .await
        .map(|_| ())
    }

    /// The provider answers with 50 types unless asked for more, and 100 at
    /// most, which is fewer than a zone has.
    pub(crate) async fn server_types(
        &self,
        path: &str,
    ) -> Result<HashMap<String, ServerType>, ApiError> {
        let per_page = SERVER_TYPES_PER_PAGE.to_string();
        let mut servers = HashMap::new();
        for page in 1.. {
            let list: ServerTypeList = self
                .get(
                    path,
                    &[("per_page", &per_page), ("page", &page.to_string())],
                )
                .await?;
            let last = list.servers.len() < SERVER_TYPES_PER_PAGE;
            let known = servers.len();
            servers.extend(list.servers);
            if last || servers.len() == known {
                break;
            }
        }
        Ok(servers)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.http.base_url, path)
    }

    fn request(&self, builder: RequestBuilder) -> RequestBuilder {
        builder.header(AUTH_HEADER, self.token.clone())
    }

    async fn execute(
        &self,
        may_retry: fn(&ApiError) -> bool,
        request: impl Fn() -> RequestBuilder,
    ) -> Result<Response, ApiError> {
        let started = Instant::now();
        let mut delay = self.http.retry_delay;
        for _ in 1..ATTEMPTS {
            match self.attempt(self.request(request())).await {
                Err(error)
                    if may_retry(&error) && started.elapsed() + delay < self.http.retry_window =>
                {
                    debug!(%error, "scaleway is sent the request again");
                }
                outcome => return outcome,
            }
            sleep(delay).await;
            delay *= 2;
        }
        self.attempt(self.request(request())).await
    }

    async fn attempt(&self, request: RequestBuilder) -> Result<Response, ApiError> {
        let response = request
            .send_traced(Peer::External)
            .await
            .map_err(|error| ApiError::Transport(error.without_url().to_string()))?;

        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }

        let body = response.text().await.unwrap_or_default();
        let parsed: ErrorBody = serde_json::from_str(&body).unwrap_or_default();
        Err(ApiError::Status {
            status: status.as_u16(),
            kind: parsed.kind,
            message: if parsed.message.is_empty() {
                status.to_string()
            } else {
                parsed.message
            },
        })
    }

    async fn decode<T: DeserializeOwned>(response: Response) -> Result<T, ApiError> {
        response
            .json()
            .await
            .map_err(|error| ApiError::Decode(error.without_url().to_string()))
    }
}

#[derive(Default, Deserialize)]
struct ErrorBody {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    message: String,
}
