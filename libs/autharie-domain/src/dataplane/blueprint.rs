use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::CoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClusterBlueprint {
    Launch,
    Starter,
    Dev,
}

impl ClusterBlueprint {
    pub const ALL: [Self; 3] = [Self::Launch, Self::Starter, Self::Dev];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Starter => "starter",
            Self::Dev => "dev",
        }
    }
}

impl fmt::Display for ClusterBlueprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ClusterBlueprint {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|blueprint| blueprint.as_str() == value)
            .ok_or_else(|| CoreError::InvalidClusterBlueprint {
                value: value.to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_blueprint_round_trips_through_its_name() {
        for blueprint in ClusterBlueprint::ALL {
            assert_eq!(
                blueprint.as_str().parse::<ClusterBlueprint>().unwrap(),
                blueprint
            );
            assert_eq!(blueprint.to_string(), blueprint.as_str());
        }
    }

    #[test]
    fn the_name_on_the_wire_is_the_name_in_the_column() {
        for blueprint in ClusterBlueprint::ALL {
            assert_eq!(
                serde_json::to_value(blueprint).unwrap(),
                serde_json::Value::String(blueprint.as_str().to_string())
            );
        }
    }

    #[test]
    fn a_name_nobody_builds_is_refused() {
        assert!(matches!(
            "business".parse::<ClusterBlueprint>(),
            Err(CoreError::InvalidClusterBlueprint { .. })
        ));
        assert!("".parse::<ClusterBlueprint>().is_err());
        assert!("Launch".parse::<ClusterBlueprint>().is_err());
    }
}
