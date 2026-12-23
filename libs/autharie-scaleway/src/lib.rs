mod catalog;
mod config;
mod error;
mod http;
mod layout;
mod listing;
mod models;
mod provisioner;
mod verifier;

#[cfg(test)]
mod fakes;
#[cfg(test)]
mod tests;

pub use catalog::{ScalewayCatalog, ScalewayPlatformCatalog};
pub use config::{DEFAULT_BASE_URL, PlatformAccount, PlatformClusters, ScalewayConfig};
pub use error::ScalewayError;
pub use provisioner::ScalewayProvisioner;
pub use verifier::{INSPECTION_PERMISSION_SET, REQUIRED_PERMISSION_SETS, ScalewayVerifier};
