pub mod ports;
pub mod service;

use std::str::FromStr;
use std::{fmt, net::IpAddr};

use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::Serialize;
use thiserror::Error;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::deployments::DeploymentId;

pub const MAX_DOMAINS_PER_DEPLOYMENT: usize = 10;
pub const MAX_NAME_CHARACTERS: usize = 253;
pub const MAX_LABEL_CHARACTERS: usize = 63;
pub const CHALLENGE_LABEL: &str = "_autharie-challenge";
pub const MAX_DOMAIN_CHARACTERS: usize = MAX_NAME_CHARACTERS - CHALLENGE_LABEL.len() - 1;
pub const TOKEN_PREFIX: &str = "autharie-verify=";
pub const FALLBACK_ZONE: &str = "autharie.local";
pub const DNS_UNANSWERED: &str = "the DNS did not answer";

pub fn verify_interval() -> Duration {
    Duration::seconds(10)
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CustomDomainError {
    #[error("{reason}")]
    Invalid { reason: String },

    #[error("no custom domain {id} on this deployment")]
    NotFound { id: Uuid },

    #[error("the domain '{name}' is already in use")]
    NameTaken { name: String },

    #[error("a deployment holds at most {MAX_DOMAINS_PER_DEPLOYMENT} custom domains")]
    DomainLimit,

    #[error("custom domains need the platform DNS zone")]
    NoZone,

    #[error("this domain was checked a moment ago: try again in {retry_after_seconds} seconds")]
    TooSoon { retry_after_seconds: i64 },
}

impl CustomDomainError {
    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid {
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(transparent)]
#[schema(value_type = String, format = Uuid)]
pub struct CustomDomainId(pub Uuid);

impl fmt::Display for CustomDomainId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DomainName(String);

impl DomainName {
    pub fn parse(raw: &str, zone: Option<&str>) -> Result<Self, CustomDomainError> {
        let trimmed = raw.trim().to_ascii_lowercase();
        let name = trimmed.strip_suffix('.').unwrap_or(&trimmed);

        if name.is_empty() {
            return Err(CustomDomainError::invalid("the name is required"));
        }
        if name.chars().count() > MAX_DOMAIN_CHARACTERS {
            return Err(CustomDomainError::invalid(format!(
                "the name is at most {MAX_DOMAIN_CHARACTERS} characters"
            )));
        }
        if name.contains('*') {
            return Err(CustomDomainError::invalid(
                "a wildcard domain is not supported",
            ));
        }
        if name.parse::<IpAddr>().is_ok() {
            return Err(CustomDomainError::invalid(
                "an IP address is not a domain name",
            ));
        }

        let labels: Vec<&str> = name.split('.').collect();
        if labels.len() < 2 {
            return Err(CustomDomainError::invalid(
                "the name needs at least two labels, like app.example.com",
            ));
        }
        for label in &labels {
            check_label(label)?;
        }
        if labels
            .last()
            .is_some_and(|label| label.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Err(CustomDomainError::invalid(
                "an IP address is not a domain name",
            ));
        }

        if let Some(zone) = zone {
            let zone = zone.trim_end_matches('.').to_ascii_lowercase();
            if name == zone || name.ends_with(&format!(".{zone}")) {
                return Err(CustomDomainError::invalid(format!(
                    "the platform zone {zone} and its subdomains cannot be used"
                )));
            }
        }

        Ok(Self(name.to_string()))
    }

    pub fn from_stored(name: String) -> Self {
        Self(name)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn challenge_name(&self) -> String {
        format!("{CHALLENGE_LABEL}.{}", self.0)
    }
}

impl fmt::Display for DomainName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn check_label(label: &str) -> Result<(), CustomDomainError> {
    if label.is_empty() {
        return Err(CustomDomainError::invalid("a label of the name is empty"));
    }
    if label.len() > MAX_LABEL_CHARACTERS {
        return Err(CustomDomainError::invalid(format!(
            "a label is at most {MAX_LABEL_CHARACTERS} characters"
        )));
    }
    if !label
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(CustomDomainError::invalid(
            "a label holds only letters, digits and hyphens",
        ));
    }
    if label.starts_with('-') || label.ends_with('-') {
        return Err(CustomDomainError::invalid(
            "a label does not start or end with a hyphen",
        ));
    }

    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
pub struct VerificationToken(String);

impl VerificationToken {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);

        Self(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    pub fn from_stored(token: String) -> Self {
        Self(token)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn expected_txt(&self) -> String {
        format!("{TOKEN_PREFIX}{}", self.0)
    }
}

impl fmt::Debug for VerificationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VerificationToken(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DomainStatus {
    Pending,
    Verified,
}

impl DomainStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Verified => "verified",
        }
    }
}

impl FromStr for DomainStatus {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pending" => Ok(Self::Pending),
            "verified" => Ok(Self::Verified),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomDomain {
    pub id: CustomDomainId,
    pub deployment_id: DeploymentId,
    pub name: DomainName,
    pub token: VerificationToken,
    pub status: DomainStatus,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub verified_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl CustomDomain {
    pub fn new(
        id: CustomDomainId,
        deployment_id: DeploymentId,
        name: DomainName,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            deployment_id,
            name,
            token: VerificationToken::generate(),
            status: DomainStatus::Pending,
            last_checked_at: None,
            last_error: None,
            verified_at: None,
            created_at: now,
        }
    }

    pub fn check_allowed(&self, now: DateTime<Utc>) -> Result<(), CustomDomainError> {
        let Some(last) = self.last_checked_at else {
            return Ok(());
        };
        let elapsed = now - last;
        if elapsed >= verify_interval() {
            return Ok(());
        }

        Err(CustomDomainError::TooSoon {
            retry_after_seconds: (verify_interval() - elapsed.max(Duration::zero())).num_seconds()
                + 1,
        })
    }

    pub fn record_check(&mut self, outcome: CheckOutcome, now: DateTime<Utc>) {
        self.last_checked_at = Some(now);
        match outcome {
            CheckOutcome::Verified => {
                if self.status != DomainStatus::Verified {
                    self.verified_at = Some(now);
                }
                self.status = DomainStatus::Verified;
                self.last_error = None;
            }
            CheckOutcome::Failed(reason) => {
                self.status = DomainStatus::Pending;
                self.verified_at = None;
                self.last_error = Some(reason);
            }
            CheckOutcome::Unanswered => {
                self.last_error = Some(DNS_UNANSWERED.to_string());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    Verified,
    Failed(String),
    Unanswered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub enum RecordType {
    #[serde(rename = "CNAME")]
    Cname,
    #[serde(rename = "TXT")]
    Txt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DomainRecord {
    #[serde(rename = "type")]
    pub record_type: RecordType,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CustomDomainView {
    pub id: CustomDomainId,
    pub name: String,
    pub status: DomainStatus,
    pub records: Vec<DomainRecord>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub verified_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl CustomDomainView {
    pub fn new(domain: &CustomDomain, hostname: &str) -> Self {
        Self {
            id: domain.id,
            name: domain.name.to_string(),
            status: domain.status,
            records: vec![
                DomainRecord {
                    record_type: RecordType::Cname,
                    name: domain.name.to_string(),
                    value: hostname.to_string(),
                },
                DomainRecord {
                    record_type: RecordType::Txt,
                    name: domain.name.challenge_name(),
                    value: domain.token.expected_txt(),
                },
            ],
            last_checked_at: domain.last_checked_at,
            last_error: domain.last_error.clone(),
            verified_at: domain.verified_at,
            created_at: domain.created_at,
        }
    }
}

pub fn normalise_target(target: &str) -> String {
    target.trim().trim_end_matches('.').to_ascii_lowercase()
}

#[cfg(test)]
mod service_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const ZONE: &str = "autharie.fr";

    fn parse(raw: &str) -> Result<DomainName, CustomDomainError> {
        DomainName::parse(raw, Some(ZONE))
    }

    #[test]
    fn spec_custom_domains_1_name_is_trimmed_lowercased_and_loses_one_trailing_dot() {
        assert_eq!(
            parse("  Auth.Example.COM.  ").unwrap().as_str(),
            "auth.example.com"
        );
        assert!(parse("auth.example.com..").is_err());
    }

    #[test]
    fn spec_custom_domains_1_every_invalid_name_is_refused() {
        let long_label = format!("{}.example.com", "a".repeat(64));
        let too_long = format!("{}.com", vec!["a".repeat(60); 5].join("."));
        let invalid = [
            "",
            "   ",
            ".",
            "localhost",
            "example",
            "*.example.com",
            "a.*.example.com",
            "192.168.1.1",
            "::1",
            "[::1]",
            "2001:db8::1",
            "-a.example.com",
            "a-.example.com",
            "a.-example.com",
            "a..example.com",
            ".example.com",
            "under_score.example.com",
            "spa ce.example.com",
            "https://example.com",
            "example.com/path",
            "exämple.com",
            "autharie.fr",
            "AUTHARIE.FR.",
            "demo.autharie.fr",
            "a.b.autharie.fr",
            long_label.as_str(),
            too_long.as_str(),
        ];

        for name in invalid {
            assert!(
                matches!(parse(name), Err(CustomDomainError::Invalid { .. })),
                "{name:?} should be refused"
            );
        }
    }

    #[test]
    fn spec_custom_domains_1_valid_names_are_accepted() {
        let longest_label = format!("{}.example.com", "a".repeat(63));
        let at_limit = format!(
            "{}.{}.{}.{}.com",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(37)
        );
        assert_eq!(at_limit.len(), MAX_DOMAIN_CHARACTERS);
        assert_eq!(MAX_DOMAIN_CHARACTERS, 233);

        for name in [
            "example.com",
            "app.example.com",
            "a-b.c-d.example.co.uk",
            "1.example.com",
            "xn--exmple-cua.com",
            "notautharie.fr",
            "autharie.fr.example.com",
            longest_label.as_str(),
            at_limit.as_str(),
        ] {
            assert!(parse(name).is_ok(), "{name:?} should be accepted");
        }
        assert!(parse(&format!("a{at_limit}")).is_err());
    }

    #[test]
    fn spec_custom_domains_1_numeric_ip_forms_are_refused() {
        for name in ["127.1", "10.1", "01.02.03.04", "app.123"] {
            assert!(
                matches!(parse(name), Err(CustomDomainError::Invalid { .. })),
                "{name:?} should be refused"
            );
        }
    }

    #[test]
    fn spec_custom_domains_1_the_zone_is_not_checked_when_there_is_none() {
        assert!(DomainName::parse("demo.autharie.fr", None).is_ok());
    }

    #[test]
    fn spec_custom_domains_2_the_token_is_32_random_bytes_in_hex() {
        let first = VerificationToken::generate();
        let second = VerificationToken::generate();

        assert_eq!(first.as_str().len(), 64);
        assert!(first.as_str().chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
        assert_eq!(
            first.expected_txt(),
            format!("autharie-verify={}", first.as_str())
        );
    }

    #[test]
    fn spec_custom_domains_2_the_view_carries_the_two_records() {
        let domain = CustomDomain::new(
            CustomDomainId(Uuid::from_u128(1)),
            DeploymentId(Uuid::from_u128(2)),
            parse("app.example.com").unwrap(),
            Utc::now(),
        );

        let value =
            serde_json::to_value(CustomDomainView::new(&domain, "demo.autharie.fr")).unwrap();

        assert_eq!(value["status"], "pending");
        assert_eq!(value["records"][0]["type"], "CNAME");
        assert_eq!(value["records"][0]["name"], "app.example.com");
        assert_eq!(value["records"][0]["value"], "demo.autharie.fr");
        assert_eq!(value["records"][1]["type"], "TXT");
        assert_eq!(
            value["records"][1]["name"],
            "_autharie-challenge.app.example.com"
        );
        assert_eq!(
            value["records"][1]["value"],
            format!("autharie-verify={}", domain.token.as_str())
        );
        assert!(value["last_checked_at"].is_null());
        assert!(value["last_error"].is_null());
        assert!(value["verified_at"].is_null());
    }
}
