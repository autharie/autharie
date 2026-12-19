#[cfg_attr(coverage_nightly, coverage(off))]
pub mod activity_repository;

pub use activity_repository::PostgresActivityRepository;
