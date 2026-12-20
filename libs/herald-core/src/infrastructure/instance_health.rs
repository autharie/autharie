use std::time::Duration;

use reqwest::Client;

use crate::domain::entities::usage::UsageTarget;
use crate::domain::ports::InstanceHealthSource;
use crate::infrastructure::usage::ferriskey::api_service_name;

pub const DEFAULT_READY_URL: &str =
    "http://{service}.{namespace}.svc.cluster.local:3333/api/health/ready";

const TIMEOUT: Duration = Duration::from_secs(5);

pub struct InClusterInstanceHealth {
    client: Client,
    ready_url: String,
    timeout: Duration,
}

impl InClusterInstanceHealth {
    pub fn new(ready_url: impl Into<String>) -> Self {
        Self {
            client: Client::new(),
            ready_url: ready_url.into(),
            timeout: TIMEOUT,
        }
    }

    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn url_for(&self, target: &UsageTarget) -> String {
        self.ready_url
            .replace("{service}", &api_service_name(&target.deployment_id))
            .replace("{namespace}", &target.namespace)
    }
}

impl InstanceHealthSource for InClusterInstanceHealth {
    async fn is_ready(&self, target: &UsageTarget) -> bool {
        self.client
            .get(self.url_for(target))
            .timeout(self.timeout)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::entities::deployment::{DeploymentId, DeploymentKind};
    use httpmock::prelude::*;

    fn target() -> UsageTarget {
        UsageTarget {
            deployment_id: DeploymentId::new("22222222-2222-2222-2222-222222222222"),
            kind: DeploymentKind::Ferriskey,
            namespace: "autharie-acme".to_string(),
        }
    }

    fn source(server: &MockServer) -> InClusterInstanceHealth {
        InClusterInstanceHealth::new(format!("{}/api/health/ready", server.base_url()))
    }

    #[tokio::test]
    async fn a_2xx_answer_is_ready() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/api/health/ready");
                then.status(204);
            })
            .await;

        assert!(source(&server).is_ready(&target()).await);
    }

    #[tokio::test]
    async fn a_500_answer_is_not_ready() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/api/health/ready");
                then.status(500);
            })
            .await;

        assert!(!source(&server).is_ready(&target()).await);
    }

    #[tokio::test]
    async fn an_answer_slower_than_the_timeout_is_not_ready() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(GET).path("/api/health/ready");
                then.status(200).delay(Duration::from_millis(500));
            })
            .await;

        let source = source(&server).with_timeout(Duration::from_millis(50));

        assert!(!source.is_ready(&target()).await);
    }

    #[tokio::test]
    async fn a_refused_connection_is_not_ready() {
        let source = InClusterInstanceHealth::new("http://127.0.0.1:1/api/health/ready");

        assert!(!source.is_ready(&target()).await);
    }

    #[test]
    fn the_default_url_follows_the_service_the_operator_creates() {
        let source = InClusterInstanceHealth::new(DEFAULT_READY_URL);

        assert_eq!(
            source.url_for(&target()),
            "http://deployment-22222222-2222-2222-2222-222222222222-api.autharie-acme.svc.cluster.local:3333/api/health/ready"
        );
    }
}
