use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::billing::{BillingError, BillingPeriod};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BillingCadence {
    #[default]
    Monthly,
    Hourly,
}

impl fmt::Display for BillingCadence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Monthly => f.write_str("monthly"),
            Self::Hourly => f.write_str("hourly"),
        }
    }
}

impl FromStr for BillingCadence {
    type Err = BillingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "monthly" => Ok(Self::Monthly),
            "hourly" => Ok(Self::Hourly),
            _ => Err(BillingError::InvalidBillingCadence {
                value: s.to_string(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Deletion,
    TierChange,
    BuildFailure,
    Suspension,
}

impl fmt::Display for EndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Deletion => f.write_str("deletion"),
            Self::TierChange => f.write_str("tier_change"),
            Self::BuildFailure => f.write_str("build_failure"),
            Self::Suspension => f.write_str("suspension"),
        }
    }
}

impl FromStr for EndReason {
    type Err = BillingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "deletion" => Ok(Self::Deletion),
            "tier_change" => Ok(Self::TierChange),
            "build_failure" => Ok(Self::BuildFailure),
            "suspension" => Ok(Self::Suspension),
            _ => Err(BillingError::InvalidEndReason {
                value: s.to_string(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct CadenceSchedule {
    pub current: BillingCadence,
    pub next: Option<(BillingCadence, BillingPeriod)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_cadence_is_monthly() {
        assert_eq!(BillingCadence::default(), BillingCadence::Monthly);
    }

    #[test]
    fn a_cadence_round_trips_through_its_name() {
        for cadence in [BillingCadence::Monthly, BillingCadence::Hourly] {
            assert_eq!(cadence.to_string().parse::<BillingCadence>(), Ok(cadence));
        }
    }

    #[test]
    fn an_unknown_cadence_is_refused() {
        assert_eq!(
            "weekly".parse::<BillingCadence>(),
            Err(BillingError::InvalidBillingCadence {
                value: "weekly".to_string()
            })
        );
    }

    #[test]
    fn an_end_reason_round_trips_through_its_name() {
        for reason in [
            EndReason::Deletion,
            EndReason::TierChange,
            EndReason::BuildFailure,
            EndReason::Suspension,
        ] {
            assert_eq!(reason.to_string().parse::<EndReason>(), Ok(reason));
        }
    }
}
