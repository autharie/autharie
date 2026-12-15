mod application;
pub(crate) mod domain;
pub(crate) mod infrastructure;

pub use application::*;
pub use domain::*;

// The one piece of infrastructure configuration the binary has to name:
// creating a client for a data plane is an act on the identity provider, and
// the credentials for it come from the same place every other one does.
pub use infrastructure::herald_identity::{FerrisKeyHeraldIdentities, RealmAdmin};

pub use infrastructure::announcement_images::{AnnouncementImages, MemoryAnnouncementImages};
pub use infrastructure::backup_store::MemoryBackupStore;
pub use infrastructure::portal_images::{MemoryPortalImages, PortalImages};

pub use infrastructure::credentials::{
    CREDENTIALS_KEY, CloudProviders, EnvelopeCredentialStore, EnvelopeVault, FixedCloudProvider,
    FixedVerdict,
};

pub use infrastructure::{
    bootstrap::{
        ArchiveStore, HelmBootstrapper, HelmConfig, HelmOutcome, HelmRelease, HelmRunner,
        TokioHelmRunner,
    },
    platform_catalog::PlatformCatalog,
    pooled::{PooledCredentialStore, PooledDataPlanes, PooledInventory, PostgresClusterQueue},
};

pub use autharie_scaleway::{
    PlatformAccount, PlatformClusters, ScalewayCatalog, ScalewayConfig, ScalewayError,
    ScalewayPlatformCatalog, ScalewayProvisioner, ScalewayVerifier,
};
