use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

use autharie_domain::CoreError;
use autharie_domain::announcements::AnnouncementId;
use autharie_domain::audit::{
    AuditChange, AuditCursor,
    fleet::{
        FleetActor, FleetAuditAction, FleetAuditBatch, FleetAuditEntry, FleetAuditEntryId,
        FleetTarget, ports::FleetAuditRepository,
    },
};
use autharie_domain::billing::TierCode;
use autharie_domain::dataplane::{
    cloud_provider::Provider,
    location::location_name,
    value_objects::{DataPlaneId, Region},
};
use autharie_domain::incidents::IncidentId;
use autharie_domain::oncall::schedule::{OverrideId, SwapId};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

#[derive(FromRow)]
struct FleetAuditRow {
    id: Uuid,
    actor_type: String,
    actor_subject: Option<String>,
    actor_client_id: Option<String>,
    actor_agent_client_id: Option<String>,
    action: String,
    target_dataplane_id: Option<Uuid>,
    target_subject: Option<String>,
    target_feature: Option<String>,
    target_announcement_id: Option<Uuid>,
    target_location: Option<String>,
    target_offer_code: Option<String>,
    target_incident_id: Option<Uuid>,
    target_oncall: Option<String>,
    change_before: Option<serde_json::Value>,
    change_after: Option<serde_json::Value>,
    recorded_at: DateTime<Utc>,
}

impl FleetAuditRow {
    fn into_entry(self) -> Result<FleetAuditEntry, CoreError> {
        let actor = parse_actor(
            &self.actor_type,
            self.actor_subject,
            self.actor_client_id.as_deref(),
            self.actor_agent_client_id,
        )?;

        let target = parse_target(TargetColumns {
            dataplane_id: self.target_dataplane_id,
            subject: self.target_subject,
            feature: self.target_feature,
            announcement_id: self.target_announcement_id,
            location: self.target_location,
            offer_code: self.target_offer_code,
            incident_id: self.target_incident_id,
            oncall: self.target_oncall,
        })?;

        let change = match (self.change_before, self.change_after) {
            (Some(before), Some(after)) => Some(AuditChange::new(before, after)?),
            (None, None) => None,
            _ => {
                return Err(CoreError::InternalError(
                    "fleet audit entry has one side of a change but not the other".to_string(),
                ));
            }
        };

        Ok(FleetAuditEntry::record(
            FleetAuditEntryId(self.id),
            actor,
            self.action.parse::<FleetAuditAction>()?,
            target,
            change,
            self.recorded_at,
        ))
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = FleetAudit, backend = Postgres)]
pub struct PostgresFleetAuditRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresFleetAuditRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl FleetAuditRepository for PostgresFleetAuditRepository<'_> {
    async fn append(&self, entry: FleetAuditEntry) -> Result<(), CoreError> {
        let ActorColumns {
            kind: actor_type,
            subject: actor_subject,
            client_id: actor_client_id,
            agent_client_id: actor_agent_client_id,
        } = actor_to_row(&entry.actor);
        let TargetColumns {
            dataplane_id: target_dataplane_id,
            subject: target_subject,
            feature: target_feature,
            announcement_id: target_announcement_id,
            location: target_location,
            offer_code: target_offer_code,
            incident_id: target_incident_id,
            oncall: target_oncall,
        } = target_to_row(&entry.target);
        let (change_before, change_after) = match &entry.change {
            Some(change) => (Some(change.before().clone()), Some(change.after().clone())),
            None => (None, None),
        };

        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
            INSERT INTO fleet_audit_log (
                id,
                actor_type,
                actor_subject,
                actor_client_id,
                actor_agent_client_id,
                action,
                target_dataplane_id,
                target_subject,
                target_feature,
                target_announcement_id,
                target_location,
                target_offer_code,
                target_incident_id,
                target_oncall,
                change_before,
                change_after,
                recorded_at
            )
            VALUES (
                $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17
            )
            "#,
                entry.id.0,
                actor_type,
                actor_subject,
                actor_client_id,
                actor_agent_client_id,
                entry.action.to_string(),
                target_dataplane_id,
                target_subject,
                target_feature,
                target_announcement_id,
                target_location,
                target_offer_code,
                target_incident_id,
                target_oncall,
                change_before,
                change_after,
                entry.recorded_at,
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to insert fleet audit entry: {e}"),
        })?;

        Ok(())
    }

    async fn list(
        &self,
        cursor: Option<AuditCursor>,
        limit: usize,
    ) -> Result<FleetAuditBatch, CoreError> {
        let rows = if let Some(cursor) = cursor {
            let (cursor_at, cursor_id) = parse_cursor(&cursor)?;
            {
                let mut tx = self.tx.lock().await;
                sqlx::query_as!(
                    FleetAuditRow,
                    r#"
                SELECT id,
                       actor_type,
                       actor_subject,
                       actor_client_id,
                       actor_agent_client_id,
                       action,
                       target_dataplane_id,
                       target_subject,
                       target_feature,
                       target_announcement_id,
                       target_location,
                       target_offer_code,
                       target_incident_id,
                       target_oncall,
                       change_before,
                       change_after,
                       recorded_at
                FROM fleet_audit_log
                WHERE (recorded_at, id) < ($1, $2)
                ORDER BY recorded_at DESC, id DESC
                LIMIT $3
                "#,
                    cursor_at,
                    cursor_id,
                    limit as i64
                )
                .fetch_all(&mut ***tx)
                .await
            }
            .map_err(|e| CoreError::DatabaseError {
                message: format!("Failed to list fleet audit entries: {e}"),
            })?
        } else {
            {
                let mut tx = self.tx.lock().await;
                sqlx::query_as!(
                    FleetAuditRow,
                    r#"
                SELECT id,
                       actor_type,
                       actor_subject,
                       actor_client_id,
                       actor_agent_client_id,
                       action,
                       target_dataplane_id,
                       target_subject,
                       target_feature,
                       target_announcement_id,
                       target_location,
                       target_offer_code,
                       target_incident_id,
                       target_oncall,
                       change_before,
                       change_after,
                       recorded_at
                FROM fleet_audit_log
                ORDER BY recorded_at DESC, id DESC
                LIMIT $1
                "#,
                    limit as i64
                )
                .fetch_all(&mut ***tx)
                .await
            }
            .map_err(|e| CoreError::DatabaseError {
                message: format!("Failed to list fleet audit entries: {e}"),
            })?
        };

        let entries = rows
            .into_iter()
            .map(FleetAuditRow::into_entry)
            .collect::<Result<Vec<FleetAuditEntry>, CoreError>>()?;

        let next_cursor = entries.last().map(|entry| {
            AuditCursor::new(format!("{}|{}", entry.recorded_at.to_rfc3339(), entry.id.0))
        });

        Ok(FleetAuditBatch {
            entries,
            next_cursor,
        })
    }
}

struct ActorColumns {
    kind: String,
    subject: Option<String>,
    client_id: Option<String>,
    agent_client_id: Option<String>,
}

fn actor_to_row(actor: &FleetActor) -> ActorColumns {
    match actor {
        FleetActor::Operator { subject, agent } => ActorColumns {
            kind: "operator".to_string(),
            subject: Some(subject.clone()),
            client_id: None,
            agent_client_id: agent.clone(),
        },
        FleetActor::Api { client_id } => ActorColumns {
            kind: "api".to_string(),
            subject: None,
            client_id: Some(client_id.clone()),
            agent_client_id: None,
        },
        FleetActor::System => ActorColumns {
            kind: "system".to_string(),
            subject: None,
            client_id: None,
            agent_client_id: None,
        },
    }
}

fn parse_actor(
    raw: &str,
    subject: Option<String>,
    client_id: Option<&str>,
    agent: Option<String>,
) -> Result<FleetActor, CoreError> {
    match raw.to_ascii_lowercase().as_str() {
        "operator" => {
            let subject = subject.ok_or_else(|| {
                CoreError::InternalError(
                    "Missing actor_subject for an operator fleet audit entry".to_string(),
                )
            })?;
            Ok(FleetActor::Operator { subject, agent })
        }
        "api" => {
            let client_id = client_id.ok_or_else(|| {
                CoreError::InternalError(
                    "Missing actor_client_id for an api fleet audit entry".to_string(),
                )
            })?;
            Ok(FleetActor::Api {
                client_id: client_id.to_string(),
            })
        }
        "system" => Ok(FleetActor::System),
        other => Err(CoreError::InternalError(format!(
            "unknown fleet audit actor type '{other}'"
        ))),
    }
}

#[derive(Default)]
struct TargetColumns {
    dataplane_id: Option<Uuid>,
    subject: Option<String>,
    feature: Option<String>,
    announcement_id: Option<Uuid>,
    location: Option<String>,
    offer_code: Option<String>,
    incident_id: Option<Uuid>,
    oncall: Option<String>,
}

fn oncall_columns(reference: String) -> TargetColumns {
    TargetColumns {
        oncall: Some(reference),
        ..Default::default()
    }
}

fn parse_oncall(raw: &str) -> Result<FleetTarget, CoreError> {
    let bad = || {
        CoreError::InternalError(format!(
            "fleet audit entry names a bad on-call target '{raw}'"
        ))
    };
    let id = |text: &str| Uuid::parse_str(text).map_err(|_| bad());
    match raw.split_once(':') {
        None if raw == "rotation" => Ok(FleetTarget::OncallRotation),
        Some(("override", text)) => Ok(FleetTarget::OncallOverride {
            id: OverrideId(id(text)?),
        }),
        Some(("swap", text)) => Ok(FleetTarget::OncallSwap {
            id: SwapId(id(text)?),
        }),
        _ => Err(bad()),
    }
}

fn target_to_row(target: &FleetTarget) -> TargetColumns {
    match target {
        FleetTarget::DataPlane { id } => TargetColumns {
            dataplane_id: Some(id.0),
            ..Default::default()
        },
        FleetTarget::Operator { subject } => TargetColumns {
            subject: Some(subject.clone()),
            ..Default::default()
        },
        FleetTarget::Feature { key } => TargetColumns {
            feature: Some(key.clone()),
            ..Default::default()
        },
        FleetTarget::Announcement { id } => TargetColumns {
            announcement_id: Some(id.0),
            ..Default::default()
        },
        FleetTarget::Location { provider, region } => TargetColumns {
            location: Some(location_name(*provider, region)),
            ..Default::default()
        },
        FleetTarget::Offer { code } => TargetColumns {
            offer_code: Some(code.to_string()),
            ..Default::default()
        },
        FleetTarget::Incident { id } => TargetColumns {
            incident_id: Some(id.0),
            ..Default::default()
        },
        FleetTarget::OncallRotation => oncall_columns("rotation".to_string()),
        FleetTarget::OncallOverride { id } => oncall_columns(format!("override:{}", id.0)),
        FleetTarget::OncallSwap { id } => oncall_columns(format!("swap:{}", id.0)),
    }
}

fn parse_location(raw: &str) -> Result<FleetTarget, CoreError> {
    raw.split_once('/')
        .and_then(|(provider, region)| {
            Some(FleetTarget::Location {
                provider: Provider::parse(provider)?,
                region: Region::new(region.to_string()),
            })
        })
        .ok_or_else(|| {
            CoreError::InternalError(format!("fleet audit entry names a bad location '{raw}'"))
        })
}

fn parse_offer(raw: &str) -> Result<FleetTarget, CoreError> {
    TierCode::parse(raw)
        .map(|code| FleetTarget::Offer { code })
        .map_err(|_| {
            CoreError::InternalError(format!("fleet audit entry names a bad offer code '{raw}'"))
        })
}

fn parse_target(columns: TargetColumns) -> Result<FleetTarget, CoreError> {
    let TargetColumns {
        dataplane_id,
        subject,
        feature,
        announcement_id,
        location,
        offer_code,
        incident_id,
        oncall,
    } = columns;
    match (
        dataplane_id,
        subject,
        feature,
        announcement_id,
        location,
        offer_code,
        incident_id,
        oncall,
    ) {
        (Some(id), None, None, None, None, None, None, None) => Ok(FleetTarget::DataPlane {
            id: DataPlaneId(id),
        }),
        (None, Some(subject), None, None, None, None, None, None) => {
            Ok(FleetTarget::Operator { subject })
        }
        (None, None, Some(key), None, None, None, None, None) => Ok(FleetTarget::Feature { key }),
        (None, None, None, Some(id), None, None, None, None) => Ok(FleetTarget::Announcement {
            id: AnnouncementId(id),
        }),
        (None, None, None, None, Some(location), None, None, None) => parse_location(&location),
        (None, None, None, None, None, Some(code), None, None) => parse_offer(&code),
        (None, None, None, None, None, None, Some(id), None) => {
            Ok(FleetTarget::Incident { id: IncidentId(id) })
        }
        (None, None, None, None, None, None, None, Some(raw)) => parse_oncall(&raw),
        (None, None, None, None, None, None, None, None) => Err(CoreError::InternalError(
            "fleet audit entry names no target".to_string(),
        )),
        _ => Err(CoreError::InternalError(
            "fleet audit entry names more than one target".to_string(),
        )),
    }
}

fn parse_cursor(cursor: &AuditCursor) -> Result<(DateTime<Utc>, Uuid), CoreError> {
    let (timestamp, id) = cursor
        .0
        .split_once('|')
        .ok_or_else(|| CoreError::InternalError("Invalid cursor format".to_string()))?;

    let parsed_at = DateTime::parse_from_rfc3339(timestamp)
        .map_err(|e| CoreError::InternalError(format!("Invalid cursor timestamp: {e}")))?
        .with_timezone(&Utc);

    let parsed_id = Uuid::parse_str(id)
        .map_err(|e| CoreError::InternalError(format!("Invalid cursor id: {e}")))?;

    Ok((parsed_at, parsed_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor_through_the_row(actor: &FleetActor) -> FleetActor {
        let columns = actor_to_row(actor);

        parse_actor(
            &columns.kind,
            columns.subject,
            columns.client_id.as_deref(),
            columns.agent_client_id,
        )
        .expect("known")
    }

    #[test]
    fn actor_round_trips_through_its_row_values() {
        for actor in [
            FleetActor::Operator {
                subject: "operator-1".to_string(),
                agent: None,
            },
            FleetActor::Operator {
                subject: "operator-1".to_string(),
                agent: Some("agent-1".to_string()),
            },
            FleetActor::Api {
                client_id: "client-1".to_string(),
            },
            FleetActor::System,
        ] {
            assert_eq!(actor_through_the_row(&actor), actor);
        }
    }

    /// The whole reason the actor is a subject here: an operator entry whose
    /// subject went missing would name nobody, and naming nobody is what this
    /// trail exists to prevent.
    #[test]
    fn parse_actor_reports_missing_fields_rather_than_naming_nobody() {
        let err = parse_actor("operator", None, None, None).unwrap_err();
        assert!(
            matches!(err, CoreError::InternalError(message) if message.contains("actor_subject"))
        );

        let err = parse_actor("api", None, None, None).unwrap_err();
        assert!(
            matches!(err, CoreError::InternalError(message) if message.contains("actor_client_id"))
        );
    }

    #[test]
    fn an_unknown_actor_type_is_reported_rather_than_guessed() {
        assert!(parse_actor("user", None, None, None).is_err());
    }

    fn through_the_row(target: &FleetTarget) -> FleetTarget {
        let columns = target_to_row(target);

        parse_target(columns).expect("known")
    }

    #[test]
    fn target_round_trips_through_its_row_values() {
        for target in [
            FleetTarget::DataPlane {
                id: DataPlaneId(Uuid::new_v4()),
            },
            FleetTarget::Operator {
                subject: "operator-1".to_string(),
            },
            FleetTarget::Feature {
                key: "customer_cloud".to_string(),
            },
            FleetTarget::Announcement {
                id: AnnouncementId(Uuid::new_v4()),
            },
            FleetTarget::Location {
                provider: Provider::Scaleway,
                region: Region::new("nl-ams"),
            },
            FleetTarget::Offer {
                code: TierCode::parse("pro-2026").expect("a valid code"),
            },
            FleetTarget::Incident {
                id: IncidentId(Uuid::new_v4()),
            },
            FleetTarget::OncallRotation,
            FleetTarget::OncallOverride {
                id: OverrideId(Uuid::new_v4()),
            },
            FleetTarget::OncallSwap {
                id: SwapId(Uuid::new_v4()),
            },
        ] {
            assert_eq!(through_the_row(&target), target);
        }
    }

    #[test]
    fn a_row_naming_no_target_or_two_is_refused() {
        let id = || Some(Uuid::new_v4());
        let text = || Some("x".to_string());

        assert!(
            parse_target(TargetColumns {
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            parse_target(TargetColumns {
                dataplane_id: id(),
                subject: text(),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            parse_target(TargetColumns {
                subject: text(),
                feature: text(),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            parse_target(TargetColumns {
                feature: text(),
                announcement_id: id(),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            parse_target(TargetColumns {
                location: text(),
                offer_code: text(),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            parse_target(TargetColumns {
                announcement_id: id(),
                offer_code: text(),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            parse_target(TargetColumns {
                location: Some("scaleway/nl-ams".to_string()),
                ..Default::default()
            })
            .is_ok()
        );
        assert!(
            parse_target(TargetColumns {
                location: Some("nowhere".to_string()),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            parse_target(TargetColumns {
                offer_code: Some("pro-2026".to_string()),
                ..Default::default()
            })
            .is_ok()
        );
        assert!(
            parse_target(TargetColumns {
                incident_id: id(),
                ..Default::default()
            })
            .is_ok()
        );
        assert!(
            parse_target(TargetColumns {
                offer_code: text(),
                incident_id: id(),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            parse_target(TargetColumns {
                offer_code: Some("Not A Code".to_string()),
                ..Default::default()
            })
            .is_err()
        );
    }

    /// Every action name is written by `Display` and read back by `FromStr`,
    /// so a variant whose two halves disagree would be written here and
    /// unreadable on the way out. The domain walks `ALL`; this asserts the
    /// column is what it walks.
    #[test]
    fn every_action_survives_the_column() {
        for action in FleetAuditAction::ALL {
            assert_eq!(
                action
                    .to_string()
                    .parse::<FleetAuditAction>()
                    .expect("known"),
                action
            );
        }
    }

    #[test]
    fn parse_cursor_handles_valid_and_invalid() {
        let cursor = AuditCursor::new("2026-01-01T00:00:00Z|aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
        let (timestamp, id) = parse_cursor(&cursor).expect("a well formed cursor");

        assert_eq!(
            timestamp,
            DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
                .expect("a valid instant")
                .with_timezone(&Utc)
        );
        assert_eq!(
            id,
            Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").expect("a valid uuid")
        );

        assert!(parse_cursor(&AuditCursor::new("bad")).is_err());
        assert!(
            parse_cursor(&AuditCursor::new(
                "not-a-time|aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
            ))
            .is_err()
        );
        assert!(parse_cursor(&AuditCursor::new("2026-01-01T00:00:00Z|not-a-uuid")).is_err());
    }
}
