mod client;
mod dns;
mod kube;

pub use client::OvhError;
pub use dns::{OvhConfig, OvhDnsProvider, warn_not_configured};
pub use kube::{OvhKubeConfig, OvhKubeProvisioner};
