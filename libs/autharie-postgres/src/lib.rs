#![cfg_attr(coverage_nightly, feature(coverage_attribute))]

// The attribute macros emit absolute `::autharie_postgres::…` paths, which do
// not resolve from inside this crate without a self-alias. Repositories in
// this crate carry `#[repository]`, so the alias is load-bearing.
extern crate self as autharie_postgres;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod action;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod agents;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod announcements;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod api_tokens;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod audit;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod backups;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod billing;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod catalog;

#[cfg_attr(coverage_nightly, coverage(off))]
#[cfg_attr(coverage_nightly, coverage(off))]
pub mod credentials;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod deployments;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod dataplane;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod auth_pages;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod custom_domains;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod exit_surveys;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod activity;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod revenue;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod features;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod iam;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod incidents;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod metrics;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod offers;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod organisation;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod oncall;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod platform;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod role;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod signals;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod smtp;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod support;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod portal_images;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod quotas;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod upgrades;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod user;

#[cfg_attr(coverage_nightly, coverage(off))]
pub mod webhooks;

/// Turns an sqlx failure into the domain's error.
///
/// It lives here because this is the only crate that knows both types: the
/// domain does not depend on sqlx, and `autharie-persistence` does not depend on
/// the domain. `#[transactional]` hands this to `with_tx`.
pub fn map_sqlx_error(error: sqlx::Error) -> autharie_domain::CoreError {
    autharie_domain::CoreError::DatabaseError {
        message: error.to_string(),
    }
}

/// Maps a domain marker to the concrete repository a backend provides for it.
///
/// This exists so `#[transactional(deployment, action)]` can resolve
/// `deployment` to `PostgresDeploymentRepository` by type rather than by
/// parsing a name into an identifier and hoping it exists. A missing
/// registration is a compile error naming the domain, not a macro expanding
/// into an unresolved path.
///
/// Repositories register themselves with `#[repository(domain = ..., backend
/// = ...)]`; nothing here needs editing when one is added.
pub mod registry {
    use autharie_persistence::SharedTx;

    /// Zero-sized markers, one per bounded context that owns a repository.
    /// They carry no data and exist only to key the `RepoFor` lookup.
    pub mod domain {
        pub struct Action;
        pub struct Activity;
        pub struct Agent;
        pub struct ChatLink;
        pub struct Announcement;
        pub struct ApiToken;
        pub struct Audit;
        pub struct AuthPage;
        pub struct Backup;
        pub struct BackupSchedule;
        pub struct BillingAccount;
        pub struct BillingCadence;
        pub struct BillingSuspension;
        pub struct CloudCredential;
        pub struct ClusterClaims;
        pub struct ClusterInventory;
        pub struct CustomDomain;
        pub struct DataPlane;
        pub struct DataPlaneAccess;
        pub struct DumpRestore;
        pub struct ExitSurvey;
        pub struct FeatureFlag;
        pub struct FleetAudit;
        pub struct Deployment;
        pub struct Iam;
        pub struct Incident;
        pub struct Metrics;
        pub struct OfferOverride;
        pub struct OncallEvent;
        pub struct OncallPage;
        pub struct OncallSchedule;
        pub struct PlatformLocation;
        pub struct PortalImage;
        pub struct Release;
        pub struct Revenue;
        pub struct Signal;
        pub struct SignalNotification;
        pub struct Smtp;
        pub struct Statement;
        pub struct Support;
        pub struct Subscription;
        pub struct Tier;
        pub struct UpgradeRun;
        pub struct Estate;
        pub struct Organisation;
        pub struct ProviderEvent;
        pub struct Quota;
        pub struct Role;
        pub struct User;
        pub struct ReachabilityCheck;
        pub struct InstanceHealth;
        pub struct SealedSecret;
        pub struct Webhook;
    }

    pub mod backend {
        pub struct Postgres;
    }

    /// The backend in use. A second one would be added as another marker and
    /// selected here; the call sites in the application layer never name it.
    pub type Backend = backend::Postgres;

    pub trait RepoFor<D> {
        type Repo<'tx>;

        fn build<'tx>(tx: &SharedTx<'tx>) -> Self::Repo<'tx>;
    }
}

/// Asserts every domain marker has a repository registered against it.
///
/// `#[transactional(x)]` resolves `x` through this table, so a repository that
/// lost its `#[repository]` attribute fails here — naming the domain — instead
/// of at whichever use case happened to ask for it first.
///
/// This lives inside the crate rather than under `tests/`: an integration test
/// is a separate crate, and the `RepoFor` impls it would need to see are
/// governed by the orphan rule. That constraint is also why the registry sits
/// here beside the repositories rather than in `autharie-persistence` next to
/// `SharedTx`.
#[cfg(test)]
mod registry_completeness {
    use crate::registry::{Backend, RepoFor, domain};

    fn assert_registered<D>()
    where
        Backend: RepoFor<D>,
    {
    }

    #[test]
    fn every_domain_has_a_postgres_repository() {
        assert_registered::<domain::Action>();
        assert_registered::<domain::Activity>();
        assert_registered::<domain::Agent>();
        assert_registered::<domain::Announcement>();
        assert_registered::<domain::ApiToken>();
        assert_registered::<domain::Audit>();
        assert_registered::<domain::Backup>();
        assert_registered::<domain::BackupSchedule>();
        assert_registered::<domain::AuthPage>();
        assert_registered::<domain::CustomDomain>();
        assert_registered::<domain::DataPlane>();
        assert_registered::<domain::DataPlaneAccess>();
        assert_registered::<domain::DumpRestore>();
        assert_registered::<domain::ExitSurvey>();
        assert_registered::<domain::Revenue>();
        assert_registered::<domain::FeatureFlag>();
        assert_registered::<domain::FleetAudit>();
        assert_registered::<domain::Deployment>();
        assert_registered::<domain::Iam>();
        assert_registered::<domain::Incident>();
        assert_registered::<domain::Metrics>();
        assert_registered::<domain::OfferOverride>();
        assert_registered::<domain::PlatformLocation>();
        assert_registered::<domain::PortalImage>();
        assert_registered::<domain::Quota>();
        assert_registered::<domain::Organisation>();
        assert_registered::<domain::Release>();
        assert_registered::<domain::OncallEvent>();
        assert_registered::<domain::OncallPage>();
        assert_registered::<domain::OncallSchedule>();
        assert_registered::<domain::ChatLink>();
        assert_registered::<domain::Signal>();
        assert_registered::<domain::SignalNotification>();
        assert_registered::<domain::Smtp>();
        assert_registered::<domain::Support>();
        assert_registered::<domain::UpgradeRun>();
        assert_registered::<domain::Role>();
        assert_registered::<domain::User>();
        assert_registered::<domain::ReachabilityCheck>();
        assert_registered::<domain::InstanceHealth>();
        assert_registered::<domain::CloudCredential>();
        assert_registered::<domain::ClusterClaims>();
        assert_registered::<domain::ClusterInventory>();
        assert_registered::<domain::SealedSecret>();
        assert_registered::<domain::Webhook>();
        assert_registered::<domain::Tier>();
        assert_registered::<domain::Subscription>();
        assert_registered::<domain::BillingAccount>();
        assert_registered::<domain::BillingCadence>();
        assert_registered::<domain::Statement>();
        assert_registered::<domain::ProviderEvent>();
        assert_registered::<domain::BillingSuspension>();
    }
}
