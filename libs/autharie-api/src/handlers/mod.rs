pub mod actions;
pub mod announcements;
pub mod audit;
pub mod billing;
pub mod cloud_credentials;
pub mod cloud_providers;
pub mod dataplanes;
pub mod deployments;
pub mod invitations;
pub mod logs;
pub mod members;
pub mod metrics;
pub mod organisations;
pub mod permissions;
pub mod platform;
pub mod portal_images;
pub mod roles;
pub mod support;
pub mod traces;
pub mod users;

pub fn default_limit() -> usize {
    10
}

#[cfg(test)]
mod tests {
    use super::default_limit;

    #[test]
    fn default_limit_is_ten() {
        assert_eq!(default_limit(), 10);
    }
}
pub mod regions;
pub mod releases;
