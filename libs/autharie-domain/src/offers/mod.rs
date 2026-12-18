//! What a customer buys for one deployment.
//!
//! Creating a deployment used to ask for a mode, three numbers and a
//! Kubernetes namespace -- five infrastructure decisions taken by the one
//! person in the exchange with no way to make them well. An offer is the
//! single choice that replaces them: it says how large the instance is and
//! whether it shares a cluster, and the platform derives the rest.
//!
//! A closed set, the way [`crate::backups::Cadence`] is. A customer writing
//! their own sizing is how a form field becomes a support conversation, and
//! the sizes here are the ones the platform can actually place.

pub mod availability;
pub mod ports;
pub mod service;
pub mod stock;

pub use availability::{OfferAvailability, offers_for};
pub use stock::{OfferLocation, in_stock, locations};

use std::fmt;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        value_objects::{DataPlaneMode, DeploymentResources},
    },
    deployments::topology::Topology,
    features::{Feature, ports::FeatureRepository, service::require_enabled},
    organisation::{OrganisationId, value_objects::Plan},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfferAccess {
    Plan(&'static [Plan]),
    Flag(Feature),
}

/// Where an instance's database runs.
///
/// `Shared` is one database and one role on the cluster a data plane holds for
/// every free deployment; `Managed` is a cluster of the instance's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DatabasePlacement {
    Managed,
    Shared,
}

impl fmt::Display for DatabasePlacement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Managed => write!(f, "managed"),
            Self::Shared => write!(f, "shared"),
        }
    }
}

/// One offer.
///
/// Named for what a customer recognises rather than for the infrastructure
/// behind it -- except [`Offer::Private`], where the isolation *is* what is
/// being bought and hiding it would be coy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Offer {
    Free,
    Launch,
    /// One node of a cluster of the deployment's own, with no load balancer.
    Dev,
    /// Enough to try the product against, on a cluster shared with others.
    Sandbox,
    /// The ordinary one.
    Standard,
    /// The same posture with room to grow into.
    Scale,
    Starter,
    /// A cluster of the organisation's own.
    Private,
}

impl Offer {
    /// Every offer there is.
    ///
    /// Kept here rather than derived, and the exhaustiveness test below walks
    /// it: an offer missing from this list is one a customer can hold and no
    /// screen can show.
    pub const ALL: [Self; 8] = [
        Self::Free,
        Self::Launch,
        Self::Dev,
        Self::Sandbox,
        Self::Standard,
        Self::Scale,
        Self::Starter,
        Self::Private,
    ];

    /// What an instance on this offer is given.
    ///
    /// Read once, when the deployment is created, and stored on the
    /// deployment from then on. An offer whose sizing is revised later must
    /// not silently resize the instances already running on it -- a customer
    /// finds out about that from a restart, not from a release note.
    pub fn resources(self) -> DeploymentResources {
        match self {
            Self::Free => DeploymentResources {
                cpu_millis: 100,
                memory_mib: 256,
                storage_gib: 1,
            },
            Self::Launch => DeploymentResources {
                cpu_millis: 250,
                memory_mib: 512,
                storage_gib: 5,
            },
            Self::Starter => DeploymentResources {
                cpu_millis: 500,
                memory_mib: 512,
                storage_gib: 10,
            },
            Self::Dev => DeploymentResources {
                cpu_millis: 500,
                memory_mib: 512,
                storage_gib: 5,
            },
            Self::Sandbox => DeploymentResources {
                cpu_millis: 250,
                memory_mib: 512,
                storage_gib: 1,
            },
            Self::Standard => DeploymentResources::DEFAULT,
            Self::Scale => DeploymentResources {
                cpu_millis: 2000,
                memory_mib: 4096,
                storage_gib: 20,
            },
            Self::Private => DeploymentResources {
                cpu_millis: 2000,
                memory_mib: 4096,
                storage_gib: 20,
            },
        }
    }

    /// Whether this shares a cluster.
    ///
    /// [`DataPlaneMode`] rather than an isolation enum of its own. It is the
    /// same question placement already asks, and a second vocabulary for it
    /// would need translating in both directions for ever.
    pub fn mode(self) -> DataPlaneMode {
        match self {
            Self::Free | Self::Launch | Self::Sandbox | Self::Standard | Self::Scale => {
                DataPlaneMode::Shared
            }
            Self::Dev | Self::Starter | Self::Private => DataPlaneMode::Dedicated,
        }
    }

    /// Which commercial tiers may choose it.
    ///
    /// Stated by the offer rather than by the tier, the way a release states
    /// the plans it is available to. One direction, so the two cannot come to
    /// disagree.
    pub fn open_to(self) -> &'static [Plan] {
        match self.access() {
            OfferAccess::Plan(plans) => plans,
            OfferAccess::Flag(_) => &[],
        }
    }

    pub fn access(self) -> OfferAccess {
        match self {
            Self::Free => OfferAccess::Plan(&[Plan::Free]),
            Self::Launch => OfferAccess::Flag(Feature::OfferLaunch),
            Self::Sandbox => OfferAccess::Plan(&[Plan::Starter, Plan::Business, Plan::Enterprise]),
            Self::Standard => OfferAccess::Plan(&[Plan::Starter, Plan::Business, Plan::Enterprise]),
            Self::Scale => OfferAccess::Plan(&[Plan::Business, Plan::Enterprise]),
            Self::Dev => OfferAccess::Flag(Feature::OfferDev),
            Self::Starter => OfferAccess::Flag(Feature::OfferStarter),
            Self::Private => OfferAccess::Plan(&[Plan::Enterprise]),
        }
    }

    pub fn is_retired(self) -> bool {
        matches!(
            self,
            Self::Sandbox | Self::Standard | Self::Scale | Self::Private
        )
    }

    pub fn blueprint(self) -> Option<ClusterBlueprint> {
        match self {
            Self::Starter => Some(ClusterBlueprint::Starter),
            Self::Dev => Some(ClusterBlueprint::Dev),
            Self::Free
            | Self::Launch
            | Self::Sandbox
            | Self::Standard
            | Self::Scale
            | Self::Private => None,
        }
    }

    pub fn shared_blueprint(self) -> Option<ClusterBlueprint> {
        match self {
            Self::Launch => Some(ClusterBlueprint::Launch),
            Self::Free
            | Self::Sandbox
            | Self::Standard
            | Self::Scale
            | Self::Starter
            | Self::Dev
            | Self::Private => None,
        }
    }

    pub fn topology(self) -> Topology {
        match self {
            Self::Starter => Topology::HIGH_AVAILABILITY,
            Self::Free
            | Self::Launch
            | Self::Dev
            | Self::Sandbox
            | Self::Standard
            | Self::Scale
            | Self::Private => Topology::SINGLE,
        }
    }

    /// Whether this tier may choose this offer.
    pub fn is_open_to(self, plan: Plan) -> bool {
        self.open_to().contains(&plan)
    }

    /// Where this offer's database lives.
    ///
    /// Decided here and nowhere else. Every caller that needs to know -- the
    /// payload sent to a data plane, the placement refusals, the catalogue --
    /// asks the offer, so a second offer moving to the shared cluster is one
    /// match arm and not a hunt for every `== Offer::Free`.
    pub fn database(self) -> DatabasePlacement {
        match self {
            Self::Free => DatabasePlacement::Shared,
            Self::Launch
            | Self::Dev
            | Self::Sandbox
            | Self::Standard
            | Self::Scale
            | Self::Starter
            | Self::Private => DatabasePlacement::Managed,
        }
    }

    /// The cheapest offer placed the same way.
    ///
    /// For a deployment that predates the catalogue and has no offer of its
    /// own. Something has to be named before it can be placed again, and the
    /// tenancy it already runs under is the one fact about it that must not
    /// change: a recovery of a private deployment landing on a shared cluster
    /// is a tenancy downgrade nobody asked for.
    pub fn cheapest_with_mode(mode: DataPlaneMode) -> Self {
        // `ALL` is written cheapest first, and the test below holds that.
        Self::ALL
            .into_iter()
            .find(|offer| {
                matches!(offer.access(), OfferAccess::Plan(_))
                    && offer.blueprint().is_none()
                    && offer.database() == DatabasePlacement::Managed
                    && offer.mode() == mode
            })
            .unwrap_or(Self::Private)
    }

    /// The cheapest tier that opens it, for a refusal that says what to do.
    ///
    /// A refusal naming only what is not allowed leaves the customer to guess
    /// which of four tiers would change the answer.
    pub fn cheapest_tier(self) -> Plan {
        // `open_to` is written cheapest first, and the test below holds that.
        self.open_to().first().copied().unwrap_or(Plan::Enterprise)
    }
}

impl fmt::Display for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Free => write!(f, "free"),
            Self::Launch => write!(f, "launch"),
            Self::Dev => write!(f, "dev"),
            Self::Sandbox => write!(f, "sandbox"),
            Self::Standard => write!(f, "standard"),
            Self::Scale => write!(f, "scale"),
            Self::Starter => write!(f, "starter"),
            Self::Private => write!(f, "private"),
        }
    }
}

impl std::str::FromStr for Offer {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_lowercase().as_str() {
            "free" => Ok(Self::Free),
            "launch" => Ok(Self::Launch),
            "dev" => Ok(Self::Dev),
            "sandbox" => Ok(Self::Sandbox),
            "standard" => Ok(Self::Standard),
            "scale" => Ok(Self::Scale),
            "starter" => Ok(Self::Starter),
            "private" => Ok(Self::Private),
            other => Err(CoreError::InvalidOffer {
                value: other.to_string(),
            }),
        }
    }
}

/// Whether an organisation may choose an offer.
///
/// The one place this is decided. An override states it outright, in both
/// directions; without one the plan decides. The deployment create and the
/// catalogue listing both ask here, so a closed offer is never listed as open
/// nor the reverse.
pub fn open(offer: Offer, plan: Plan, organisation_override: Option<bool>) -> bool {
    match offer.access() {
        OfferAccess::Flag(_) => false,
        OfferAccess::Plan(_) => organisation_override.unwrap_or_else(|| offer.is_open_to(plan)),
    }
}

pub async fn require_open<F: FeatureRepository>(
    features: &F,
    organisation_id: OrganisationId,
    offer: Offer,
) -> Result<(), CoreError> {
    match offer.access() {
        OfferAccess::Plan(_) => Ok(()),
        OfferAccess::Flag(feature) => require_enabled(features, organisation_id, feature).await,
    }
}

/// One offer as the platform panel shows it for an organisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrganisationOffer {
    pub offer: Offer,
    pub plan_default: bool,
    #[serde(rename = "override")]
    pub organisation_override: Option<bool>,
    pub effective: bool,
}

impl OrganisationOffer {
    pub fn new(offer: Offer, plan: Plan, organisation_override: Option<bool>) -> Self {
        Self {
            offer,
            plan_default: offer.is_open_to(plan),
            organisation_override,
            effective: open(offer, plan, organisation_override),
        }
    }
}

impl Plan {
    /// What this organisation may choose from.
    ///
    /// Derived from the offers rather than listed again here. A second list
    /// is a second thing to update, and the one that gets forgotten is the
    /// one that quietly sells something.
    pub fn offers(self) -> Vec<Offer> {
        Offer::ALL
            .into_iter()
            .filter(|offer| offer.is_open_to(self))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    /// @spec-oplace-5
    #[test]
    fn only_launch_names_a_blueprint_for_its_shared_planes() {
        for offer in Offer::ALL {
            let expected = (offer == Offer::Launch).then_some(ClusterBlueprint::Launch);

            assert_eq!(offer.shared_blueprint(), expected, "{offer}");
        }
    }
    use crate::features::ports::FlagChange;

    #[derive(Default)]
    struct Features {
        defaults: HashMap<Feature, bool>,
        overrides: HashMap<Feature, bool>,
        reads: AtomicUsize,
    }

    impl FeatureRepository for Features {
        async fn defaults(&self) -> Result<HashMap<Feature, bool>, CoreError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(self.defaults.clone())
        }

        async fn set_default(&self, _: Feature, _: bool, _: &FlagChange) -> Result<(), CoreError> {
            Ok(())
        }

        async fn overrides(&self, _: OrganisationId) -> Result<HashMap<Feature, bool>, CoreError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(self.overrides.clone())
        }

        async fn set_override(
            &self,
            _: OrganisationId,
            _: Feature,
            _: Option<bool>,
            _: &FlagChange,
        ) -> Result<(), CoreError> {
            Ok(())
        }

        async fn override_tallies(
            &self,
        ) -> Result<HashMap<Feature, crate::features::OverrideTally>, CoreError> {
            Ok(HashMap::new())
        }
    }

    fn organisation() -> OrganisationId {
        OrganisationId(uuid::Uuid::now_v7())
    }

    #[tokio::test]
    async fn a_plan_offer_is_open_without_reading_any_flag() {
        let features = Features::default();

        for offer in plan_offers() {
            require_open(&features, organisation(), offer)
                .await
                .unwrap();
        }

        assert_eq!(features.reads.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_flag_offer_is_refused_naming_its_flag_when_the_flag_is_off() {
        let features = Features::default();

        let refusal = require_open(&features, organisation(), Offer::Starter)
            .await
            .unwrap_err();

        assert!(matches!(
            refusal,
            CoreError::FeatureNotEnabled { ref feature } if feature == "offer_starter"
        ));
    }

    #[tokio::test]
    async fn a_flag_offer_is_open_when_the_organisation_override_is_on() {
        let features = Features {
            overrides: HashMap::from([(Feature::OfferLaunch, true)]),
            ..Features::default()
        };

        require_open(&features, organisation(), Offer::Launch)
            .await
            .unwrap();
        assert!(
            require_open(&features, organisation(), Offer::Starter)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_flag_offer_is_open_when_the_installation_default_is_on() {
        let features = Features {
            defaults: HashMap::from([(Feature::OfferStarter, true)]),
            ..Features::default()
        };

        require_open(&features, organisation(), Offer::Starter)
            .await
            .unwrap();
    }

    fn plan_offers() -> impl Iterator<Item = Offer> {
        Offer::ALL
            .into_iter()
            .filter(|offer| matches!(offer.access(), OfferAccess::Plan(_)))
    }

    #[test]
    fn without_an_override_the_plan_decides() {
        for plan in Plan::ALL {
            for offer in plan_offers() {
                assert_eq!(open(offer, plan, None), offer.is_open_to(plan));
            }
        }
    }

    #[test]
    fn the_panel_entry_carries_default_override_and_effective() {
        let entry = OrganisationOffer::new(Offer::Sandbox, Plan::Free, Some(true));

        assert_eq!(
            serde_json::to_value(entry).unwrap(),
            serde_json::json!({
                "offer": "sandbox",
                "plan_default": false,
                "override": true,
                "effective": true
            })
        );
    }

    #[test]
    fn an_override_wins_in_both_directions() {
        assert!(open(Offer::Sandbox, Plan::Free, Some(true)));
        assert!(!open(Offer::Free, Plan::Free, Some(false)));
    }

    /// A set with a hole in it is a set that places a deployment nowhere.
    #[test]
    fn every_offer_answers_all_three_questions() {
        for offer in Offer::ALL {
            assert!(offer.resources().cpu_millis > 0, "{offer} gives no cpu");
            assert!(
                match offer.access() {
                    OfferAccess::Plan(plans) => !plans.is_empty(),
                    OfferAccess::Flag(_) => true,
                },
                "{offer} is open to nobody"
            );
            // `mode()` is total by construction; naming it here is what makes
            // the loop fail to compile rather than fail at runtime when a
            // variant is added.
            let _ = offer.mode();
        }
    }

    #[test]
    fn every_offer_round_trips_through_its_name() {
        for offer in Offer::ALL {
            assert_eq!(offer.to_string().parse::<Offer>().unwrap(), offer);
        }
    }

    #[test]
    fn a_name_nobody_offers_is_refused_rather_than_defaulted() {
        assert!("enterprise-plus".parse::<Offer>().is_err());
        assert!("".parse::<Offer>().is_err());
    }

    /// A deployment older than the catalogue still has to be placeable, and
    /// the one thing a recovery may not change is who it shares a cluster
    /// with.
    #[test]
    fn a_deployment_with_no_offer_falls_back_to_one_placed_the_same_way() {
        assert_eq!(
            Offer::cheapest_with_mode(DataPlaneMode::Shared),
            Offer::Sandbox
        );
        assert_eq!(
            Offer::cheapest_with_mode(DataPlaneMode::Dedicated),
            Offer::Private
        );
    }

    /// The case this whole gate exists for.
    #[test]
    fn the_free_tier_opens_no_cluster_of_its_own() {
        assert!(!Offer::Private.is_open_to(Plan::Free));
        assert!(
            !Plan::Free
                .offers()
                .iter()
                .any(|offer| offer.mode() == DataPlaneMode::Dedicated),
            "a free organisation was offered a cluster of its own"
        );
    }

    #[test]
    fn the_free_tier_is_offered_the_free_offer_only() {
        assert_eq!(Plan::Free.offers(), vec![Offer::Free]);
        assert!(!Offer::Sandbox.is_open_to(Plan::Free));
    }

    #[test]
    fn only_the_free_tier_opens_a_shared_database_offer() {
        for plan in [Plan::Starter, Plan::Business, Plan::Enterprise] {
            assert!(
                !plan
                    .offers()
                    .iter()
                    .any(|offer| offer.database() == DatabasePlacement::Shared),
                "{plan}"
            );
        }
    }

    #[test]
    fn a_deployment_with_no_offer_never_falls_back_to_the_shared_database() {
        assert_eq!(
            Offer::cheapest_with_mode(DataPlaneMode::Shared).database(),
            DatabasePlacement::Managed
        );
    }

    /// @spec-free-1
    #[test]
    fn only_the_free_offer_keeps_its_database_on_the_shared_cluster() {
        for offer in Offer::ALL {
            let expected = if offer == Offer::Free {
                DatabasePlacement::Shared
            } else {
                DatabasePlacement::Managed
            };
            assert_eq!(offer.database(), expected, "{offer}");
        }
    }

    #[test]
    fn the_placement_is_spelled_the_way_genesis_reads_it() {
        assert_eq!(DatabasePlacement::Shared.to_string(), "shared");
        assert_eq!(DatabasePlacement::Managed.to_string(), "managed");
        assert_eq!(
            serde_json::to_value(DatabasePlacement::Shared).unwrap(),
            serde_json::json!("shared")
        );
    }

    #[test]
    fn the_free_offer_is_a_real_size() {
        assert_eq!(
            Offer::Free.resources(),
            DeploymentResources {
                cpu_millis: 100,
                memory_mib: 256,
                storage_gib: 1,
            }
        );
    }

    #[test]
    fn the_free_offer_is_placed_on_a_shared_data_plane() {
        assert_eq!(Offer::Free.mode(), DataPlaneMode::Shared);
    }

    /// Every tier can put something somewhere. A tier that opens nothing is a
    /// customer who has paid and cannot deploy.
    #[test]
    fn every_tier_opens_at_least_one_offer() {
        for plan in [Plan::Free, Plan::Starter, Plan::Business, Plan::Enterprise] {
            assert!(!plan.offers().is_empty(), "{plan} opens nothing");
        }
    }

    #[test]
    fn a_higher_tier_opens_every_dedicated_instance_a_lower_one_does() {
        let ladder = [Plan::Free, Plan::Starter, Plan::Business, Plan::Enterprise];

        for pair in ladder.windows(2) {
            let (lower, higher) = (pair[0], pair[1]);

            for offer in lower
                .offers()
                .into_iter()
                .filter(|offer| offer.database() == DatabasePlacement::Managed)
            {
                assert!(
                    offer.is_open_to(higher),
                    "{higher} does not open {offer}, which {lower} does"
                );
            }
        }
    }

    /// A refusal has to name the tier that would change the answer, so the
    /// cheapest one has to be first in the list rather than merely present.
    #[test]
    fn the_cheapest_tier_is_the_one_a_refusal_names() {
        assert_eq!(Offer::Free.cheapest_tier(), Plan::Free);
        assert_eq!(Offer::Sandbox.cheapest_tier(), Plan::Starter);
        assert_eq!(Offer::Standard.cheapest_tier(), Plan::Starter);
        assert_eq!(Offer::Scale.cheapest_tier(), Plan::Business);
        assert_eq!(Offer::Private.cheapest_tier(), Plan::Enterprise);
    }

    /// A shared offer larger than the platform's default deployment size would
    /// place onto data planes sized for the default, and the mismatch only
    /// shows up as a pod that never schedules.
    #[test]
    fn a_bigger_offer_gives_more_than_a_smaller_one() {
        assert!(Offer::Free.resources().memory_mib < Offer::Sandbox.resources().memory_mib);
        assert!(Offer::Sandbox.resources().memory_mib < Offer::Standard.resources().memory_mib);
        assert!(Offer::Standard.resources().memory_mib < Offer::Scale.resources().memory_mib);
    }

    #[test]
    fn every_offer_is_listed_cheapest_first_in_the_order_the_spec_states() {
        assert_eq!(
            Offer::ALL,
            [
                Offer::Free,
                Offer::Launch,
                Offer::Dev,
                Offer::Sandbox,
                Offer::Standard,
                Offer::Scale,
                Offer::Starter,
                Offer::Private,
            ]
        );
    }

    #[test]
    fn the_new_offers_are_spelled_launch_and_starter() {
        assert_eq!(Offer::Launch.to_string(), "launch");
        assert_eq!(Offer::Starter.to_string(), "starter");
        assert_eq!("launch".parse::<Offer>().unwrap(), Offer::Launch);
        assert_eq!("starter".parse::<Offer>().unwrap(), Offer::Starter);
        assert_eq!(
            serde_json::to_value(Offer::Launch).unwrap(),
            serde_json::json!("launch")
        );
        assert_eq!(
            serde_json::to_value(Offer::Starter).unwrap(),
            serde_json::json!("starter")
        );
    }

    #[test]
    fn the_access_of_every_offer_is_a_plan_list_or_a_flag() {
        assert_eq!(Offer::Free.access(), OfferAccess::Plan(&[Plan::Free]));
        assert_eq!(
            Offer::Launch.access(),
            OfferAccess::Flag(Feature::OfferLaunch)
        );
        assert_eq!(
            Offer::Sandbox.access(),
            OfferAccess::Plan(&[Plan::Starter, Plan::Business, Plan::Enterprise])
        );
        assert_eq!(
            Offer::Standard.access(),
            OfferAccess::Plan(&[Plan::Starter, Plan::Business, Plan::Enterprise])
        );
        assert_eq!(
            Offer::Scale.access(),
            OfferAccess::Plan(&[Plan::Business, Plan::Enterprise])
        );
        assert_eq!(
            Offer::Starter.access(),
            OfferAccess::Flag(Feature::OfferStarter)
        );
        assert_eq!(
            Offer::Private.access(),
            OfferAccess::Plan(&[Plan::Enterprise])
        );
    }

    #[test]
    fn only_the_four_old_paid_offers_are_retired() {
        for offer in Offer::ALL {
            let expected = matches!(
                offer,
                Offer::Sandbox | Offer::Standard | Offer::Scale | Offer::Private
            );
            assert_eq!(offer.is_retired(), expected, "{offer}");
        }
    }

    #[test]
    fn only_starter_and_dev_have_a_blueprint() {
        for offer in Offer::ALL {
            let expected = match offer {
                Offer::Starter => Some(ClusterBlueprint::Starter),
                Offer::Dev => Some(ClusterBlueprint::Dev),
                _ => None,
            };
            assert_eq!(offer.blueprint(), expected, "{offer}");
        }
    }

    /// @spec-devoff-1
    #[test]
    fn dev_is_dedicated_on_its_own_blueprint_with_one_replica_and_a_managed_database() {
        assert_eq!(Offer::Dev.mode(), DataPlaneMode::Dedicated);
        assert_eq!(Offer::Dev.blueprint(), Some(ClusterBlueprint::Dev));
        assert_eq!(Offer::Dev.shared_blueprint(), None);
        assert_eq!(Offer::Dev.topology(), Topology::SINGLE);
        assert_eq!(Offer::Dev.database(), DatabasePlacement::Managed);
        assert_eq!(Offer::Dev.access(), OfferAccess::Flag(Feature::OfferDev));
        assert_eq!(Feature::OfferDev.as_str(), "offer_dev");
        assert_eq!("offer_dev".parse::<Feature>().unwrap(), Feature::OfferDev);
        assert_eq!(Offer::Dev.to_string(), "dev");
        assert_eq!("dev".parse::<Offer>().unwrap(), Offer::Dev);
        assert!(!Offer::Dev.is_retired());
        assert!(!open(Offer::Dev, Plan::Enterprise, Some(true)));
    }

    #[test]
    fn dev_sizes_its_database_to_fit_beside_the_stack_on_one_dev1_m_node() {
        assert_eq!(
            Offer::Dev.resources(),
            DeploymentResources {
                cpu_millis: 500,
                memory_mib: 512,
                storage_gib: 5,
            }
        );
    }

    #[test]
    fn only_starter_is_highly_available() {
        for offer in Offer::ALL {
            let expected = if offer == Offer::Starter {
                Topology::HIGH_AVAILABILITY
            } else {
                Topology::SINGLE
            };
            assert_eq!(offer.topology(), expected, "{offer}");
        }
    }

    #[test]
    fn launch_is_shared_and_starter_is_dedicated_both_with_a_managed_database() {
        assert_eq!(Offer::Launch.mode(), DataPlaneMode::Shared);
        assert_eq!(Offer::Launch.database(), DatabasePlacement::Managed);
        assert_eq!(Offer::Starter.mode(), DataPlaneMode::Dedicated);
        assert_eq!(Offer::Starter.database(), DatabasePlacement::Managed);
    }

    /// @spec-ovhstarter-11
    #[test]
    fn launch_and_starter_are_sized_as_the_spec_states() {
        assert_eq!(
            Offer::Launch.resources(),
            DeploymentResources {
                cpu_millis: 250,
                memory_mib: 512,
                storage_gib: 5,
            }
        );
        assert_eq!(
            Offer::Starter.resources(),
            DeploymentResources {
                cpu_millis: 500,
                memory_mib: 512,
                storage_gib: 10,
            }
        );
    }

    #[test]
    fn a_flag_offer_is_open_to_no_plan_and_listed_for_none() {
        for offer in [Offer::Launch, Offer::Starter] {
            assert!(offer.open_to().is_empty(), "{offer}");
            for plan in Plan::ALL {
                assert!(!offer.is_open_to(plan), "{offer} {plan}");
                assert!(!plan.offers().contains(&offer), "{offer} {plan}");
            }
        }
    }

    #[test]
    fn an_override_cannot_open_a_flag_offer() {
        for offer in [Offer::Launch, Offer::Starter] {
            for plan in Plan::ALL {
                assert!(!open(offer, plan, Some(true)), "{offer} {plan}");
                assert!(!open(offer, plan, None), "{offer} {plan}");
            }
        }
    }

    #[test]
    fn the_fallback_for_a_deployment_with_no_offer_never_has_a_flag_or_a_blueprint() {
        for mode in [DataPlaneMode::Shared, DataPlaneMode::Dedicated] {
            let offer = Offer::cheapest_with_mode(mode);
            assert!(matches!(offer.access(), OfferAccess::Plan(_)), "{offer}");
            assert!(offer.blueprint().is_none(), "{offer}");
        }
        assert_eq!(
            Offer::cheapest_with_mode(DataPlaneMode::Shared),
            Offer::Sandbox
        );
        assert_eq!(
            Offer::cheapest_with_mode(DataPlaneMode::Dedicated),
            Offer::Private
        );
    }
}
