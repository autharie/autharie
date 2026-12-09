#[cfg_attr(coverage_nightly, coverage(off))]
pub mod auth_page_repository;

pub use auth_page_repository::PostgresAuthPageRepository;
