#[cfg_attr(coverage_nightly, coverage(off))]
pub mod announcement_repository;

pub use announcement_repository::PostgresAnnouncementRepository;
