#[cfg_attr(coverage_nightly, coverage(off))]
pub mod revenue_repository;

pub use revenue_repository::PostgresRevenueRepository;
