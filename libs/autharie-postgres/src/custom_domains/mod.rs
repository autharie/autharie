#[cfg_attr(coverage_nightly, coverage(off))]
pub mod custom_domain_repository;

pub use custom_domain_repository::PostgresCustomDomainRepository;
