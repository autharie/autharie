use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    activity::{Activity, ActivityWindow, ports::ActivityService, service::ActivityServiceImpl},
};
use autharie_macros::transactional;

use crate::{AutharieService, policy::PlatformRightsPolicy};

impl ActivityService for AutharieService {
    #[transactional(activity)]
    async fn platform_activity(
        &self,
        identity: Identity,
        window: ActivityWindow,
    ) -> Result<Activity, CoreError> {
        ActivityServiceImpl::new(activity_repository, PlatformRightsPolicy::new())
            .report(identity, window)
            .await
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::{Identity, User};
    use chrono::{Duration, Utc};
    use sqlx::postgres::PgPoolOptions;

    use super::*;

    #[tokio::test]
    async fn reading_the_activity_maps_a_pool_error() {
        let pool = PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(50))
            .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
            .expect("valid database url");
        let identity = Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "user".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        });
        let to = Utc::now();
        let window = ActivityWindow::try_new(to - Duration::days(1), to, 3600).unwrap();

        let result = AutharieService::new(pool)
            .platform_activity(identity, window)
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }
}
