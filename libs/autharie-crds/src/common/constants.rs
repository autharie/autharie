// API Group
pub const API_GROUP: &str = "autharie.fr";

// API Version
pub const API_VERSION: &str = "v1alpha1";

// Condition types
pub const CONDITION_READY: &str = "Ready";
pub const CONDITION_AVAILABLE: &str = "Available";
pub const CONDITION_PROGRESSING: &str = "Progressing";
pub const CONDITION_DEGRADED: &str = "Degraded";
/// Set to `False` on an `IdentityInstance` while its database cannot archive
/// its WAL, absent otherwise.
pub const CONDITION_ARCHIVING_HEALTHY: &str = "ArchivingHealthy";
/// Set to `False` on an `IdentityInstance` until it serves for the first time,
/// absent afterwards. Its transition time is when the operator started.
pub const CONDITION_STARTED: &str = "Started";

// Reasons
pub const REASON_DEPLOYING: &str = "Deploying";
pub const REASON_DEPLOYED: &str = "Deployed";
pub const REASON_FAILED: &str = "Failed";
pub const REASON_UPDATING: &str = "Updating";
pub const REASON_DELETING: &str = "Deleting";

// Default values
pub const DEFAULT_REPLICAS: i32 = 1;
pub const DEFAULT_CPU_REQUEST: &str = "500m";
pub const DEFAULT_MEMORY_REQUEST: &str = "1Gi";
pub const DEFAULT_CPU_LIMIT: &str = "2000m";
pub const DEFAULT_MEMORY_LIMIT: &str = "2Gi";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_constants_are_expected() {
        assert_eq!(API_GROUP, "autharie.fr");
        assert_eq!(API_VERSION, "v1alpha1");
    }

    #[test]
    fn default_resource_values_are_non_empty() {
        assert_eq!(DEFAULT_CPU_REQUEST, "500m");
        assert_eq!(DEFAULT_MEMORY_REQUEST, "1Gi");
        assert_eq!(DEFAULT_CPU_LIMIT, "2000m");
        assert_eq!(DEFAULT_MEMORY_LIMIT, "2Gi");
        assert_eq!(DEFAULT_REPLICAS, 1);
    }
}
