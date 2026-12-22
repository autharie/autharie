pub mod auth;
pub mod control_plane_repository;
pub mod dto;

use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(15);

/// Every call made with this client is one the sync cycle waits for, and
/// `reqwest` on its own would wait for ever.
fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TIMEOUT)
        .build()
        .expect("a client with only timeouts set builds")
}

#[cfg(test)]
mod tests {
    use super::auth::ControlPlaneAuth;
    use super::control_plane_repository::HttpControlPlaneRepository;
    use crate::domain::entities::dataplane::DataPlaneId;
    use crate::domain::ports::ControlPlaneRepository;
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn a_server_that_accepts_and_never_answers_is_given_up_on() {
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", silent.local_addr().unwrap());
        let control_plane =
            HttpControlPlaneRepository::new(&url, ControlPlaneAuth::Static("token".to_string()));
        let auth = ControlPlaneAuth::client_credentials(&url, "herald", "secret");

        let (deployments, token) = tokio::time::timeout(Duration::from_secs(60), async {
            (
                control_plane
                    .list_deployments(&DataPlaneId::new("dp"))
                    .await,
                auth.bearer().await,
            )
        })
        .await
        .expect("both calls end by themselves");

        assert!(deployments.is_err());
        assert!(token.is_err());
    }
}
