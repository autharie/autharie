//! How much of a thing a deployment may hold.
//!
//! A quota has two sources. The offer a deployment was bought on says what it
//! gets, in [`default_quota`]; platform staff can replace that for one
//! organisation, whatever its plan, and the replacement applies to each of the
//! organisation's deployments. The override is the more specific statement, so
//! it wins in both directions.
//!
//! The kinds are a closed set, the way [`crate::features::Feature`] is, and the
//! defaults a total function over them: a kind with no default for some offer
//! would be a quota that silently means "none" or "any".

pub mod ports;
pub mod service;

#[cfg(test)]
pub mod fixtures;

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{CoreError, billing::TierLimits, offers::Offer, organisation::value_objects::Plan};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum QuotaKind {
    /// Measured and shown, never enforced.
    Users,
    McpServers,
    Policies,
    Webhooks,
}

impl QuotaKind {
    pub const ALL: [Self; 4] = [
        Self::Users,
        Self::McpServers,
        Self::Policies,
        Self::Webhooks,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Users => "users",
            Self::McpServers => "mcp_servers",
            Self::Policies => "policies",
            Self::Webhooks => "webhooks",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::Users => "Users of the deployment (measured, not enforced).",
            Self::McpServers => "MCP servers registered on a deployment.",
            Self::Policies => "Agent policies on a deployment.",
            Self::Webhooks => "Webhooks on a deployment.",
        }
    }

    /// Whether going over refuses anything.
    pub fn is_enforced(&self) -> bool {
        !matches!(self, Self::Users)
    }
}

impl fmt::Display for QuotaKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for QuotaKind {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == value)
            .ok_or_else(|| CoreError::UnknownQuota {
                value: value.to_string(),
            })
    }
}

/// What an organisation as a whole may hold, as opposed to one deployment.
///
/// A second enum rather than more variants of [`QuotaKind`]: the two scopes
/// take their defaults from different things, an offer for the first and a
/// plan for this one, and one match over both could not say which.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OrganisationQuotaKind {
    Deployments,
    Members,
}

impl OrganisationQuotaKind {
    pub const ALL: [Self; 2] = [Self::Deployments, Self::Members];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Deployments => "deployments",
            Self::Members => "members",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::Deployments => "Live deployments of the organisation, whatever their offer.",
            Self::Members => "Members of the organisation plus its pending invitations.",
        }
    }
}

impl fmt::Display for OrganisationQuotaKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OrganisationQuotaKind {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == value)
            .ok_or_else(|| CoreError::UnknownQuota {
                value: value.to_string(),
            })
    }
}

/// A limit, or the absence of one.
///
/// Tagged on the wire rather than a bare number with `null` for unlimited:
/// an optional quota (an override that may not exist) would then have two
/// meanings for `null`. `0` is a real quota: none may be created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", content = "max", rename_all = "snake_case")]
pub enum Quota {
    Limited(u32),
    Unlimited,
}

impl Quota {
    pub fn allows(&self, held: usize) -> bool {
        match self {
            Self::Limited(max) => held < *max as usize,
            Self::Unlimited => true,
        }
    }
}

/// What each offer allows.
///
/// A deployment that has no offer (created before offers existed) is not
/// limited by default: its resources were never picked from a list, and
/// capping it would be a decision nobody made. An override still applies.
pub fn default_quota(offer: Option<Offer>, kind: QuotaKind) -> Quota {
    let Some(offer) = offer else {
        return Quota::Unlimited;
    };

    match kind {
        QuotaKind::Users => Quota::Unlimited,
        QuotaKind::McpServers => match offer {
            Offer::Free => Quota::Limited(1),
            Offer::Sandbox | Offer::Launch | Offer::Dev => Quota::Limited(3),
            Offer::Standard | Offer::Starter => Quota::Limited(10),
            Offer::Scale => Quota::Limited(50),
            Offer::Private => Quota::Unlimited,
        },
        QuotaKind::Policies => match offer {
            Offer::Free => Quota::Limited(5),
            Offer::Sandbox | Offer::Launch | Offer::Dev => Quota::Limited(20),
            Offer::Standard | Offer::Starter => Quota::Limited(100),
            Offer::Scale => Quota::Limited(500),
            Offer::Private => Quota::Unlimited,
        },
        QuotaKind::Webhooks => match offer {
            Offer::Free => Quota::Limited(5),
            Offer::Launch
            | Offer::Dev
            | Offer::Sandbox
            | Offer::Standard
            | Offer::Scale
            | Offer::Starter
            | Offer::Private => Quota::Limited(25),
        },
    }
}

pub fn resolve(
    organisation_override: Option<Quota>,
    offer: Option<Offer>,
    kind: QuotaKind,
) -> Quota {
    organisation_override.unwrap_or_else(|| default_quota(offer, kind))
}

/// An editor offer's own limit for a kind: no limit unless it sets one.
pub fn tier_quota(limits: &TierLimits, kind: QuotaKind) -> Quota {
    let max = match kind {
        QuotaKind::Users => limits.users,
        QuotaKind::McpServers => limits.mcp_servers,
        QuotaKind::Policies => limits.policies,
        QuotaKind::Webhooks => limits.webhooks,
    };

    max.map_or(Quota::Unlimited, Quota::Limited)
}

/// `limits` is the deployment's editor offer, when it has one: its limit
/// replaces the offer default, an organisation override still wins.
pub fn resolve_in(
    organisation_override: Option<Quota>,
    limits: Option<&TierLimits>,
    offer: Option<Offer>,
    kind: QuotaKind,
) -> Quota {
    organisation_override.unwrap_or_else(|| match limits {
        Some(limits) => tier_quota(limits, kind),
        None => default_quota(offer, kind),
    })
}

/// The organisation-scope limit on deployments for the offer being created:
/// an editor offer's limit replaces the plan constant, an override still wins.
pub fn resolve_deployments_in(
    organisation_override: Option<Quota>,
    limits: Option<&TierLimits>,
    plan: Plan,
) -> Quota {
    organisation_override.unwrap_or_else(|| match limits {
        Some(limits) => limits.deployments.map_or(Quota::Unlimited, Quota::Limited),
        None => plan_default(plan, OrganisationQuotaKind::Deployments),
    })
}

/// What each plan allows an organisation as a whole.
pub fn plan_default(plan: Plan, kind: OrganisationQuotaKind) -> Quota {
    let max = match kind {
        OrganisationQuotaKind::Deployments => plan.max_instances(),
        OrganisationQuotaKind::Members => plan.max_users(),
    };

    Quota::Limited(u32::try_from(max).unwrap_or(u32::MAX))
}

pub fn resolve_for_plan(
    organisation_override: Option<Quota>,
    plan: Plan,
    kind: OrganisationQuotaKind,
) -> Quota {
    organisation_override.unwrap_or_else(|| plan_default(plan, kind))
}

/// One organisation-scope kind as the platform panel shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrganisationScopeQuota {
    pub kind: OrganisationQuotaKind,
    pub description: &'static str,
    pub plan_default: Quota,
    #[serde(rename = "override")]
    pub organisation_override: Option<Quota>,
    pub effective: Quota,
    pub held: usize,
}

impl OrganisationScopeQuota {
    pub fn new(
        kind: OrganisationQuotaKind,
        plan: Plan,
        organisation_override: Option<Quota>,
        held: usize,
    ) -> Self {
        Self {
            kind,
            description: kind.description(),
            plan_default: plan_default(plan, kind),
            organisation_override,
            effective: resolve_for_plan(organisation_override, plan, kind),
            held,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct OfferDefault {
    pub offer: Offer,
    pub quota: Quota,
}

/// One kind as the platform panel shows it for an organisation.
///
/// The default is listed per offer rather than as one value: an organisation
/// can hold deployments on several offers, and the override replaces the
/// default of each of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrganisationQuota {
    pub kind: QuotaKind,
    pub description: &'static str,
    pub enforced: bool,
    pub defaults: Vec<OfferDefault>,
    pub organisation_override: Option<Quota>,
}

impl OrganisationQuota {
    pub fn new(kind: QuotaKind, organisation_override: Option<Quota>) -> Self {
        Self {
            kind,
            description: kind.description(),
            enforced: kind.is_enforced(),
            defaults: Offer::ALL
                .into_iter()
                .map(|offer| OfferDefault {
                    offer,
                    quota: default_quota(Some(offer), kind),
                })
                .collect(),
            organisation_override,
        }
    }
}

/// One kind as a deployment is held to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct EffectiveQuota {
    pub kind: QuotaKind,
    pub quota: Quota,
    pub overridden: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_and_starter_take_the_quotas_of_sandbox_and_standard() {
        for kind in [
            QuotaKind::Users,
            QuotaKind::McpServers,
            QuotaKind::Policies,
            QuotaKind::Webhooks,
        ] {
            assert_eq!(
                default_quota(Some(Offer::Launch), kind),
                default_quota(Some(Offer::Sandbox), kind)
            );
            assert_eq!(
                default_quota(Some(Offer::Starter), kind),
                default_quota(Some(Offer::Standard), kind)
            );
        }
    }

    /// @offer-editor-A8
    #[test]
    fn an_editor_offer_limit_replaces_the_default_and_an_override_wins() {
        let limits = TierLimits {
            mcp_servers: Some(2),
            ..TierLimits::default()
        };

        assert_eq!(
            resolve_in(
                None,
                Some(&limits),
                Some(Offer::Scale),
                QuotaKind::McpServers
            ),
            Quota::Limited(2)
        );
        assert_eq!(
            resolve_in(None, Some(&limits), Some(Offer::Scale), QuotaKind::Webhooks),
            Quota::Unlimited
        );
        assert_eq!(
            resolve_in(
                Some(Quota::Limited(5)),
                Some(&limits),
                Some(Offer::Scale),
                QuotaKind::McpServers
            ),
            Quota::Limited(5)
        );
    }

    /// @offer-editor-A11
    #[test]
    fn without_an_editor_offer_the_code_defaults_apply_unchanged() {
        for offer in [None, Some(Offer::Free), Some(Offer::Scale)] {
            for kind in QuotaKind::ALL {
                assert_eq!(
                    resolve_in(None, None, offer, kind),
                    default_quota(offer, kind)
                );
            }
        }
        assert_eq!(
            resolve_deployments_in(None, None, Plan::Free),
            plan_default(Plan::Free, OrganisationQuotaKind::Deployments)
        );
    }

    /// @offer-editor-A7
    #[test]
    fn an_editor_offer_deployments_limit_replaces_the_plan_constant() {
        let one = TierLimits {
            deployments: Some(1),
            ..TierLimits::default()
        };

        assert_eq!(
            resolve_deployments_in(None, Some(&one), Plan::Enterprise),
            Quota::Limited(1)
        );
        assert_eq!(
            resolve_deployments_in(None, Some(&TierLimits::default()), Plan::Free),
            Quota::Unlimited
        );
        assert_eq!(
            resolve_deployments_in(Some(Quota::Limited(4)), Some(&one), Plan::Free),
            Quota::Limited(4)
        );
    }

    #[test]
    fn every_kind_round_trips_through_its_key() {
        for kind in QuotaKind::ALL {
            assert_eq!(kind.as_str().parse::<QuotaKind>().unwrap(), kind);
            assert_eq!(kind.to_string(), kind.as_str());
        }
    }

    #[test]
    fn the_key_on_the_wire_is_the_key_in_the_column() {
        for kind in QuotaKind::ALL {
            assert_eq!(
                serde_json::to_value(kind).unwrap(),
                serde_json::Value::String(kind.as_str().to_string())
            );
        }
    }

    #[test]
    fn no_two_kinds_share_a_key() {
        let mut keys: Vec<_> = QuotaKind::ALL.iter().map(QuotaKind::as_str).collect();
        let before = keys.len();
        keys.sort();
        keys.dedup();

        assert_eq!(keys.len(), before);
    }

    #[test]
    fn a_key_nobody_defined_is_refused() {
        assert!(matches!(
            "nope".parse::<QuotaKind>(),
            Err(CoreError::UnknownQuota { .. })
        ));
    }

    #[test]
    fn every_kind_has_a_default_for_every_offer() {
        for kind in QuotaKind::ALL {
            for offer in Offer::ALL {
                let _ = default_quota(Some(offer), kind);
            }
            assert_eq!(default_quota(None, kind), Quota::Unlimited, "{kind}");
        }
    }

    #[test]
    fn the_free_offer_is_held_to_the_beta_grid() {
        assert_eq!(
            default_quota(Some(Offer::Free), QuotaKind::McpServers),
            Quota::Limited(1)
        );
        assert_eq!(
            default_quota(Some(Offer::Free), QuotaKind::Policies),
            Quota::Limited(5)
        );
        assert_eq!(
            default_quota(Some(Offer::Free), QuotaKind::Webhooks),
            Quota::Limited(5)
        );
    }

    #[test]
    fn the_webhook_defaults_are_what_the_plan_gave() {
        for offer in Offer::ALL {
            let plan_gave = if offer == Offer::Free { 5 } else { 25 };

            assert_eq!(
                default_quota(Some(offer), QuotaKind::Webhooks),
                Quota::Limited(plan_gave),
                "{offer}"
            );
        }
    }

    #[test]
    fn a_private_deployment_has_no_object_limit() {
        for kind in [QuotaKind::McpServers, QuotaKind::Policies] {
            assert_eq!(default_quota(Some(Offer::Private), kind), Quota::Unlimited);
        }
    }

    #[test]
    fn users_are_never_limited_by_default() {
        for offer in Offer::ALL {
            assert_eq!(
                default_quota(Some(offer), QuotaKind::Users),
                Quota::Unlimited
            );
        }
        assert!(!QuotaKind::Users.is_enforced());
    }

    #[test]
    fn a_limit_allows_up_to_its_value_and_no_further() {
        let two = Quota::Limited(2);

        assert!(two.allows(0));
        assert!(two.allows(1));
        assert!(!two.allows(2));
        assert!(!two.allows(3));
    }

    #[test]
    fn a_limit_of_zero_allows_nothing() {
        assert!(!Quota::Limited(0).allows(0));
    }

    #[test]
    fn unlimited_allows_anything() {
        assert!(Quota::Unlimited.allows(usize::MAX));
    }

    #[test]
    fn an_override_beats_the_default_in_both_directions() {
        let kind = QuotaKind::McpServers;

        assert_eq!(
            resolve(Some(Quota::Limited(9)), Some(Offer::Free), kind),
            Quota::Limited(9)
        );
        assert_eq!(
            resolve(Some(Quota::Limited(1)), Some(Offer::Scale), kind),
            Quota::Limited(1)
        );
        assert_eq!(
            resolve(Some(Quota::Unlimited), Some(Offer::Free), kind),
            Quota::Unlimited
        );
    }

    #[test]
    fn without_an_override_the_offer_decides() {
        assert_eq!(
            resolve(None, Some(Offer::Free), QuotaKind::Policies),
            Quota::Limited(5)
        );
    }

    #[test]
    fn an_override_applies_to_a_deployment_that_has_no_offer() {
        assert_eq!(
            resolve(Some(Quota::Limited(2)), None, QuotaKind::Policies),
            Quota::Limited(2)
        );
    }

    #[test]
    fn a_quota_is_tagged_on_the_wire() {
        assert_eq!(
            serde_json::to_value(Quota::Limited(3)).unwrap(),
            serde_json::json!({ "type": "limited", "max": 3 })
        );
        assert_eq!(
            serde_json::to_value(Quota::Unlimited).unwrap(),
            serde_json::json!({ "type": "unlimited" })
        );
        assert_eq!(
            serde_json::from_value::<Quota>(serde_json::json!({ "type": "limited", "max": 0 }))
                .unwrap(),
            Quota::Limited(0)
        );
        assert_eq!(
            serde_json::from_value::<Quota>(serde_json::json!({ "type": "unlimited" })).unwrap(),
            Quota::Unlimited
        );
    }

    #[test]
    fn no_override_and_an_unlimited_override_are_told_apart() {
        let none = OrganisationQuota::new(QuotaKind::Policies, None);
        let unlimited = OrganisationQuota::new(QuotaKind::Policies, Some(Quota::Unlimited));

        assert_ne!(
            serde_json::to_value(&none).unwrap()["organisation_override"],
            serde_json::to_value(&unlimited).unwrap()["organisation_override"]
        );
    }

    #[test]
    fn the_panel_lists_a_default_for_every_offer() {
        let view = OrganisationQuota::new(QuotaKind::Policies, Some(Quota::Limited(7)));

        assert_eq!(view.defaults.len(), Offer::ALL.len());
        assert_eq!(view.organisation_override, Some(Quota::Limited(7)));
    }

    #[test]
    fn every_organisation_kind_round_trips_through_its_key() {
        for kind in OrganisationQuotaKind::ALL {
            assert_eq!(
                kind.as_str().parse::<OrganisationQuotaKind>().unwrap(),
                kind
            );
            assert_eq!(
                serde_json::to_value(kind).unwrap(),
                serde_json::Value::String(kind.as_str().to_string())
            );
        }
        assert!(matches!(
            "nope".parse::<OrganisationQuotaKind>(),
            Err(CoreError::UnknownQuota { .. })
        ));
    }

    #[test]
    fn the_two_scopes_never_share_a_wire_key() {
        let mut keys: Vec<_> = QuotaKind::ALL
            .iter()
            .map(QuotaKind::as_str)
            .chain(
                OrganisationQuotaKind::ALL
                    .iter()
                    .map(OrganisationQuotaKind::as_str),
            )
            .collect();
        let before = keys.len();
        keys.sort();
        keys.dedup();

        assert_eq!(keys.len(), before);
    }

    #[test]
    fn every_organisation_kind_has_a_default_for_every_plan() {
        for kind in OrganisationQuotaKind::ALL {
            for plan in Plan::ALL {
                let _ = plan_default(plan, kind);
            }
        }
    }

    #[test]
    fn the_plan_defaults_are_the_grid() {
        let grid = |kind| {
            Plan::ALL
                .into_iter()
                .map(|plan| plan_default(plan, kind))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            grid(OrganisationQuotaKind::Deployments),
            [1, 5, 20, 100].map(Quota::Limited)
        );
        assert_eq!(
            grid(OrganisationQuotaKind::Members),
            [2, 10, 50, 100].map(Quota::Limited)
        );
    }

    #[test]
    fn an_organisation_override_beats_the_plan_in_both_directions() {
        let kind = OrganisationQuotaKind::Deployments;

        assert_eq!(
            resolve_for_plan(Some(Quota::Limited(2)), Plan::Free, kind),
            Quota::Limited(2)
        );
        assert_eq!(
            resolve_for_plan(Some(Quota::Limited(1)), Plan::Enterprise, kind),
            Quota::Limited(1)
        );
        assert_eq!(
            resolve_for_plan(None, Plan::Starter, kind),
            Quota::Limited(5)
        );
    }

    #[test]
    fn the_organisation_scope_entry_is_shaped_as_the_panel_reads_it() {
        let entry = OrganisationScopeQuota::new(
            OrganisationQuotaKind::Members,
            Plan::Free,
            Some(Quota::Unlimited),
            1,
        );

        assert_eq!(
            serde_json::to_value(&entry).unwrap(),
            serde_json::json!({
                "kind": "members",
                "description": OrganisationQuotaKind::Members.description(),
                "plan_default": { "type": "limited", "max": 2 },
                "override": { "type": "unlimited" },
                "effective": { "type": "unlimited" },
                "held": 1
            })
        );
    }
}
