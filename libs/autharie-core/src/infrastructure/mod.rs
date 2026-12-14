pub mod announcement_images;
pub mod backup_store;
pub mod bootstrap;
pub mod credentials;
pub mod herald_identity;
// Only `role` survives here. Every other module re-exported a repository the
// application layer used to name explicitly; `#[transactional]` resolves those
// through the registry now, so the re-exports were dead. `role` stays because
// the permission provider needs a second repository built by hand.
pub mod logs;
pub mod platform_catalog;
pub mod platform_realm;
pub mod pooled;
pub mod portal_images;
pub mod role;
