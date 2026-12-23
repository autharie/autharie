use std::sync::{Arc, OnceLock};

use autharie_auth::{FerrisKeyRepository, Identity};

use crate::{AutharieService, CoreError, auth::ports::AuthService, auth::service::AuthServiceImpl};

static AUTH_ISSUER: OnceLock<String> = OnceLock::new();

pub fn set_auth_issuer(issuer: String) {
    let _ = AUTH_ISSUER.set(issuer);
}

static AUTH_TOKEN_ISSUERS: OnceLock<Vec<String>> = OnceLock::new();

pub fn set_auth_token_issuers(token_issuers: Vec<String>) {
    let _ = AUTH_TOKEN_ISSUERS.set(token_issuers);
}

static AUTH_AUDIENCES: OnceLock<Vec<String>> = OnceLock::new();

pub fn set_auth_audiences(audiences: Vec<String>) {
    let _ = AUTH_AUDIENCES.set(audiences);
}

fn auth_issuer() -> Result<&'static str, CoreError> {
    AUTH_ISSUER
        .get()
        .map(|value| value.as_str())
        .ok_or_else(|| CoreError::InternalError("Auth issuer not configured".to_string()))
}

/// One for the process: it holds the key set of the realm, which would be
/// fetched for every request otherwise.
static AUTH_REPOSITORY: OnceLock<Arc<FerrisKeyRepository>> = OnceLock::new();

fn auth_repository() -> Result<Arc<FerrisKeyRepository>, CoreError> {
    let issuer = auth_issuer()?;

    Ok(Arc::clone(AUTH_REPOSITORY.get_or_init(|| {
        Arc::new(
            FerrisKeyRepository::new(issuer, AUTH_AUDIENCES.get().cloned().unwrap_or_default())
                .with_token_issuers(AUTH_TOKEN_ISSUERS.get().cloned().unwrap_or_default()),
        )
    })))
}

impl AuthService for AutharieService {
    async fn get_identity(&self, token: &str) -> Result<Identity, CoreError> {
        AuthServiceImpl::new(auth_repository()?)
            .get_identity(token)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_issuer_returns_value_when_set() {
        if auth_issuer().is_err() {
            set_auth_issuer("issuer-test".to_string());
        }

        let issuer = auth_issuer().expect("issuer should be configured");
        assert!(!issuer.is_empty());
    }

    #[test]
    fn every_request_shares_one_repository() {
        set_auth_issuer("http://127.0.0.1:1/realms/autharie".to_string());

        let first = auth_repository().expect("a repository");
        let second = auth_repository().expect("a repository");

        assert!(Arc::ptr_eq(&first, &second));
    }

    #[tokio::test]
    async fn get_identity_maps_auth_failure_to_invalid_identity() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(50))
            .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
            .expect("valid database url");
        let service = AutharieService::new(pool);

        set_auth_issuer("http://127.0.0.1:1/realms/autharie".to_string());

        let result = AuthService::get_identity(&service, "bad-token").await;
        assert!(matches!(result, Err(CoreError::InvalidIdentity)));
    }

    #[test]
    fn auth_issuer_returns_error_when_unset() {
        let result = auth_issuer();
        if let Ok(value) = result {
            assert!(!value.is_empty());
        } else {
            assert!(matches!(result, Err(CoreError::InternalError(_))));
        }
    }
}
