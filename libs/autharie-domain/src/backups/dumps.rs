use std::str::FromStr;
use std::{fmt, future::Future};

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use serde::{Serialize, Serializer};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{CoreError, backups::ObjectStoreError, deployments::DeploymentId};

pub const DUMP_RESTORE_DEADLINE: Duration = Duration::hours(2);

pub const DUMP_RESTORE_OVERDUE_REASON: &str = "the data plane did not answer within two hours";

const NAME_LENGTH: usize = 16;
const DUMP_SUFFIX: &str = ".dump";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DumpName {
    value: String,
    taken_at: DateTime<Utc>,
}

impl DumpName {
    pub fn new(value: &str) -> Result<Self, CoreError> {
        Self::taken_at_of(value)
            .map(|taken_at| Self {
                value: value.to_string(),
                taken_at,
            })
            .ok_or_else(|| CoreError::InvalidDumpName {
                value: value.to_string(),
            })
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn taken_at(&self) -> DateTime<Utc> {
        self.taken_at
    }

    fn taken_at_of(value: &str) -> Option<DateTime<Utc>> {
        let bytes = value.as_bytes();
        let shaped = bytes.len() == NAME_LENGTH
            && bytes[8] == b'T'
            && bytes[15] == b'Z'
            && bytes
                .iter()
                .enumerate()
                .all(|(at, byte)| matches!(at, 8 | 15) || byte.is_ascii_digit());
        if !shaped {
            return None;
        }

        let number = |from: usize, to: usize| value[from..to].parse::<u32>().ok();
        let date = NaiveDate::from_ymd_opt(
            i32::try_from(number(0, 4)?).ok()?,
            number(4, 6)?,
            number(6, 8)?,
        )?;

        Utc.from_local_datetime(&date.and_hms_opt(
            number(9, 11)?,
            number(11, 13)?,
            number(13, 15)?,
        )?)
        .single()
    }
}

impl fmt::Display for DumpName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value)
    }
}

impl Serialize for DumpName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.value)
    }
}

pub fn dump_prefix(deployment: &DeploymentId) -> String {
    format!("dumps/{}/", deployment.0)
}

pub fn dump_key(deployment: &DeploymentId, name: &DumpName) -> String {
    format!("{}{}{DUMP_SUFFIX}", dump_prefix(deployment), name)
}

pub fn dump_name_of_key(deployment: &DeploymentId, key: &str) -> Option<DumpName> {
    key.strip_prefix(&dump_prefix(deployment))
        .and_then(|file| file.strip_suffix(DUMP_SUFFIX))
        .and_then(|stem| DumpName::new(stem).ok())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Dump {
    /// The moment the dump was taken, as written in its file name: `20261020T023117Z`.
    #[schema(value_type = String)]
    pub name: DumpName,
    pub taken_at: DateTime<Utc>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DumpRestoreStatus {
    Requested,
    Succeeded,
    Failed,
}

impl DumpRestoreStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }
}

impl FromStr for DumpRestoreStatus {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "requested" => Ok(Self::Requested),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            other => Err(CoreError::InternalError(format!(
                "'{other}' is not a dump restore status"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DumpRestore {
    pub id: Uuid,
    #[schema(value_type = String)]
    pub dump: DumpName,
    pub status: DumpRestoreStatus,
    pub requested_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
}

pub trait DumpStore: Send + Sync {
    fn list_dumps(
        &self,
        deployment: &DeploymentId,
    ) -> impl Future<Output = Result<Vec<Dump>, ObjectStoreError>> + Send;
}

pub trait DumpRestoreRepository: Send + Sync {
    fn request(
        &self,
        id: Uuid,
        deployment: &DeploymentId,
        dump: &DumpName,
        requested_by: Option<Uuid>,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<DumpRestore, CoreError>> + Send;

    fn latest(
        &self,
        deployment: &DeploymentId,
    ) -> impl Future<Output = Result<Option<DumpRestore>, CoreError>> + Send;

    fn settle(
        &self,
        id: Uuid,
        deployment: &DeploymentId,
        status: DumpRestoreStatus,
        reason: Option<&str>,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<DumpRestore>, CoreError>> + Send;

    fn fail_overdue(
        &self,
        before: DateTime<Utc>,
        reason: &str,
    ) -> impl Future<Output = Result<u64, CoreError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    #[test]
    fn a_dump_name_is_the_moment_it_was_taken() {
        let name = DumpName::new("20261020T023117Z").unwrap();

        assert_eq!(name.as_str(), "20261020T023117Z");
        assert_eq!(name.to_string(), "20261020T023117Z");
        assert_eq!(
            name.taken_at(),
            Utc.with_ymd_and_hms(2026, 10, 20, 2, 31, 17).unwrap()
        );
        assert_eq!(name.taken_at().second(), 17);
    }

    #[test]
    fn names_of_the_wrong_shape_are_refused() {
        for value in [
            "",
            "20261020T023117",
            "20261020T023117Z ",
            "20261020t023117Z",
            "20261020T023117z",
            "20261020 023117Z",
            "2026102T0231177Z",
            "2026-10-20T02:31Z",
            "２０２６１０２０T023117Z",
            "../20261020T0231Z",
            "20261020T023117Z.dump",
            "+0261020T023117Z",
        ] {
            assert!(
                matches!(DumpName::new(value), Err(CoreError::InvalidDumpName { .. })),
                "{value:?} was accepted"
            );
        }
    }

    #[test]
    fn dates_and_times_that_do_not_exist_are_refused() {
        for value in [
            "20261320T023117Z",
            "20261032T023117Z",
            "20260230T023117Z",
            "20261020T243117Z",
            "20261020T026017Z",
            "20261020T023160Z",
            "20261000T023117Z",
        ] {
            assert!(DumpName::new(value).is_err(), "{value:?} was accepted");
        }
    }

    #[test]
    fn a_leap_day_exists_only_in_a_leap_year() {
        assert!(DumpName::new("20240229T000000Z").is_ok());
        assert!(DumpName::new("20250229T000000Z").is_err());
    }

    #[test]
    fn a_dump_is_filed_under_its_deployment() {
        let deployment = DeploymentId(Uuid::from_u128(7));
        let name = DumpName::new("20261020T023117Z").unwrap();

        assert_eq!(
            dump_key(&deployment, &name),
            "dumps/00000000-0000-0000-0000-000000000007/20261020T023117Z.dump"
        );
    }

    #[test]
    fn only_well_named_dump_files_of_that_deployment_have_a_name() {
        let deployment = DeploymentId(Uuid::from_u128(7));
        let other = DeploymentId(Uuid::from_u128(8));
        let prefix = dump_prefix(&deployment);

        assert_eq!(
            dump_name_of_key(&deployment, &format!("{prefix}20261020T023117Z.dump"))
                .map(|name| name.to_string()),
            Some("20261020T023117Z".to_string())
        );
        assert!(dump_name_of_key(&deployment, &format!("{prefix}20261020T023117Z.sql")).is_none());
        assert!(dump_name_of_key(&deployment, &format!("{prefix}latest.dump")).is_none());
        assert!(
            dump_name_of_key(&deployment, &format!("{prefix}x/20261020T023117Z.dump")).is_none()
        );
        assert!(dump_name_of_key(&other, &format!("{prefix}20261020T023117Z.dump")).is_none());
    }

    #[test]
    fn a_status_survives_its_name() {
        for status in [
            DumpRestoreStatus::Requested,
            DumpRestoreStatus::Succeeded,
            DumpRestoreStatus::Failed,
        ] {
            assert_eq!(
                DumpRestoreStatus::from_str(status.as_str()).unwrap(),
                status
            );
        }
        assert!(DumpRestoreStatus::from_str("done").is_err());
    }

    #[test]
    fn a_dump_serialises_its_name_as_text() {
        let dump = Dump {
            name: DumpName::new("20261020T023117Z").unwrap(),
            taken_at: Utc.with_ymd_and_hms(2026, 10, 20, 2, 31, 17).unwrap(),
            size_bytes: 12,
        };

        let json = serde_json::to_value(&dump).unwrap();

        assert_eq!(json["name"], "20261020T023117Z");
        assert_eq!(json["size_bytes"], 12);
    }
}
