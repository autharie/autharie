#[cfg_attr(coverage_nightly, coverage(off))]
pub mod api_token_repository;

pub use api_token_repository::PostgresApiTokenRepository;
