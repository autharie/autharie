use autharie_auth::{Identity, User};
use autharie_domain::{
    CoreError,
    audit::fleet::{FleetAuditAction, FleetTarget, ports::FleetAuditRepository},
    dataplane::value_objects::DataPlaneId,
    incidents::{
        DiscordRefs, IncidentId, IncidentState, IncidentText, IncidentTitle, IncidentView,
        Severity,
        ports::{IncidentFilter, IncidentRepository},
        postmortem::PostmortemUrl,
        service::{IncidentServiceImpl, OpenIncident, announce_all_signals_closed},
    },
    platform::{PlatformRight, PlatformRights, ports::PlatformPolicy},
    signals::{Signal, SignalId, SignalKind, SignalSubject, ports::SignalRepository},
};
use autharie_persistence::{SharedTx, in_scratch_tx, with_tx};
use autharie_postgres::{
    audit::PostgresFleetAuditRepository, incidents::PostgresIncidentRepository,
    oncall::PostgresOncallEventRepository, signals::PostgresSignalRepository,
};
use chrono::{DateTime, Duration, SubsecRound, Utc};
use std::str::FromStr;
use uuid::Uuid;

mod support;
use support::pool;

struct Allowing;

impl PlatformPolicy for Allowing {
    async fn require(&self, _: Identity, _: PlatformRight) -> Result<(), CoreError> {
        Ok(())
    }

    async fn rights_of(&self, _: Identity) -> Result<PlatformRights, CoreError> {
        Ok(PlatformRights::everything())
    }
}

type Service<'tx> = IncidentServiceImpl<
    PostgresIncidentRepository<'tx>,
    PostgresSignalRepository<'tx>,
    PostgresOncallEventRepository<'tx>,
    PostgresFleetAuditRepository<'tx>,
    Allowing,
>;

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn mentions(error: CoreError, constraint: &str) -> bool {
    format!("{error:?}").contains(constraint)
}

fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(6)
}

fn service<'tx>(tx: &SharedTx<'tx>) -> Service<'tx> {
    IncidentServiceImpl::new(
        PostgresIncidentRepository::new(tx),
        PostgresSignalRepository::new(tx),
        PostgresOncallEventRepository::new(tx),
        PostgresFleetAuditRepository::new(tx),
        Allowing,
    )
}

fn operator(id: &str) -> Identity {
    Identity::User(User {
        scopes: Vec::new(),
        act: None,
        id: id.to_string(),
        username: id.to_string(),
        email: None,
        name: None,
        roles: vec![],
    })
}

fn command(title: &str) -> OpenIncident {
    OpenIncident {
        title: IncidentTitle::from_str(title).expect("a title"),
        severity: Severity::Sev2,
        description: None,
        subject: None,
        signals: Vec::new(),
        follows: None,
    }
}

fn text(raw: &str) -> IncidentText {
    IncidentText::from_str(raw).expect("a text")
}

fn signal(key: &str) -> Signal {
    Signal::open(
        SignalId(Uuid::new_v4()),
        SignalKind::DataplaneHeartbeatStale,
        SignalSubject::Dataplane {
            id: DataPlaneId(Uuid::new_v4()),
        },
        format!("{key}-{}", Uuid::new_v4()),
        "stale".to_string(),
        now(),
    )
}

async fn open(service: &Service<'_>, title: &str) -> IncidentView {
    service
        .open_incident(operator("alice"), command(title), now())
        .await
        .expect("opened")
}

async fn event_kinds(tx: &SharedTx<'_>, incident: IncidentId) -> Vec<String> {
    let mut conn = tx.lock().await;
    sqlx::query_scalar!(
        r#"
        SELECT kind AS "kind!"
        FROM oncall_events
        WHERE data->'incident'->'incident'->>'id' = $1
        ORDER BY sequence
        "#,
        incident.0.to_string(),
    )
    .fetch_all(&mut ***conn)
    .await
    .expect("events")
}

async fn timeline_kinds(tx: &SharedTx<'_>, incident: IncidentId) -> Vec<String> {
    let mut conn = tx.lock().await;
    sqlx::query_scalar!(
        r#"SELECT kind AS "kind!" FROM incident_timeline WHERE incident_id = $1 ORDER BY at, id"#,
        incident.0,
    )
    .fetch_all(&mut ***conn)
    .await
    .expect("timeline")
}

async fn audited(tx: &SharedTx<'_>, incident: IncidentId) -> i64 {
    let mut conn = tx.lock().await;
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM fleet_audit_log WHERE target_incident_id = $1"#,
        incident.0,
    )
    .fetch_one(&mut ***conn)
    .await
    .expect("audit")
}

#[tokio::test]
async fn incident_numbers_increase() {
    let Some(pool) = pool().await else {
        return;
    };

    let numbers = in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let first = open(&service, "first").await.incident.number;
        let second = open(&service, "second").await.incident.number;
        let third = open(&service, "third").await.incident.number;
        Ok::<_, CoreError>([first, second, third])
    })
    .await
    .expect("opened");

    assert!(numbers[0] < numbers[1] && numbers[1] < numbers[2]);
}

#[tokio::test]
async fn the_table_refuses_a_state_that_contradicts_its_columns() {
    let Some(pool) = pool().await else {
        return;
    };

    let resolved_without_resolution = in_scratch_tx(&pool, map_err, async |tx| {
        let mut conn = tx.lock().await;
        sqlx::query!(
            "INSERT INTO incidents (id, title, severity, state, opened_at, resolved_at) \
             VALUES ($1, 't', 'sev1', 'resolved', now(), now())",
            Uuid::new_v4(),
        )
        .execute(&mut ***conn)
        .await
        .map(drop)
        .map_err(map_err)
    })
    .await;

    let acknowledged_without_responsible = in_scratch_tx(&pool, map_err, async |tx| {
        let mut conn = tx.lock().await;
        sqlx::query!(
            "INSERT INTO incidents (id, title, severity, state, opened_at, acknowledged_at) \
             VALUES ($1, 't', 'sev1', 'acknowledged', now(), now())",
            Uuid::new_v4(),
        )
        .execute(&mut ***conn)
        .await
        .map(drop)
        .map_err(map_err)
    })
    .await;

    let open_with_a_responsible = in_scratch_tx(&pool, map_err, async |tx| {
        let mut conn = tx.lock().await;
        sqlx::query!(
            "INSERT INTO incidents (id, title, severity, state, opened_at, responsible) \
             VALUES ($1, 't', 'sev1', 'open', now(), 'alice')",
            Uuid::new_v4(),
        )
        .execute(&mut ***conn)
        .await
        .map(drop)
        .map_err(map_err)
    })
    .await;

    let two_subjects = in_scratch_tx(&pool, map_err, async |tx| {
        let mut conn = tx.lock().await;
        sqlx::query!(
            "INSERT INTO incidents (id, title, severity, state, opened_at, subject_kind, \
             subject_dataplane_id, subject_action_id) \
             VALUES ($1, 't', 'sev1', 'open', now(), 'dataplane', $2, $3)",
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        )
        .execute(&mut ***conn)
        .await
        .map(drop)
        .map_err(map_err)
    })
    .await;

    assert!(mentions(
        resolved_without_resolution.expect_err("refused"),
        "incidents_resolved_has_a_resolution"
    ));
    assert!(mentions(
        acknowledged_without_responsible.expect_err("refused"),
        "incidents_acknowledged_has_a_responsible"
    ));
    assert!(mentions(
        open_with_a_responsible.expect_err("refused"),
        "incidents_open_has_nothing_after"
    ));
    assert!(mentions(
        two_subjects.expect_err("refused"),
        "incidents_subject_is_whole"
    ));
}

#[tokio::test]
async fn every_write_leaves_one_timeline_entry_one_event_and_one_audit_entry() {
    let Some(pool) = pool().await else {
        return;
    };

    in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let signals = PostgresSignalRepository::new(&tx);
        let attached = signal("attach");
        signals.write(attached.clone()).await?;

        let id = open(&service, "db down").await.incident.id;
        service.take(operator("alice"), id, now()).await?;
        service
            .change_severity(operator("alice"), id, Severity::Sev1, now())
            .await?;
        service
            .add_note(operator("alice"), id, text("restarted"), None, now())
            .await?;
        service
            .attach_signal(operator("alice"), id, attached.id, now())
            .await?;
        service
            .attach_signal(operator("alice"), id, attached.id, now())
            .await?;
        let resolved = service
            .resolve(operator("alice"), id, text("fixed"), now())
            .await?;

        let kinds = [
            "incident.opened",
            "incident.taken",
            "incident.severity_changed",
            "incident.note_added",
            "incident.signal_attached",
            "incident.resolved",
        ];
        assert_eq!(event_kinds(&tx, id).await, kinds);
        assert_eq!(
            timeline_kinds(&tx, id).await,
            [
                "opened",
                "taken",
                "severity_changed",
                "note",
                "signal_attached",
                "resolved"
            ]
        );
        assert_eq!(audited(&tx, id).await, 6);
        assert!(resolved.actions.is_empty());
        assert_eq!(resolved.incident.state, IncidentState::Resolved);
        assert_eq!(resolved.incident.signals, [attached.id]);

        let stored = PostgresIncidentRepository::new(&tx)
            .find(id)
            .await?
            .expect("stored");
        assert_eq!(stored, resolved.incident);

        let trail = PostgresFleetAuditRepository::new(&tx)
            .list(None, 500)
            .await?;
        let mine: Vec<_> = trail
            .entries
            .iter()
            .filter(|entry| entry.target == FleetTarget::Incident { id })
            .collect();
        assert_eq!(mine.len(), 6);
        assert!(
            mine.iter()
                .any(|entry| entry.action == FleetAuditAction::IncidentResolved)
        );
        Ok::<_, CoreError>(())
    })
    .await
    .expect("scenario");
}

#[tokio::test]
async fn a_failure_after_a_write_leaves_nothing_behind() {
    let Some(pool) = pool().await else {
        return;
    };
    let mut written = None;

    let result: Result<(), CoreError> = with_tx(&pool, map_err, async |tx| {
        let view = open(&service(&tx), "never committed").await;
        written = Some(view.incident.id);
        Err(CoreError::InternalError("boom".to_string()))
    })
    .await;
    let id = written.expect("written inside");

    assert!(result.is_err());
    let incidents = sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM incidents WHERE id = $1"#,
        id.0
    )
    .fetch_one(&pool)
    .await
    .expect("count");
    let events = sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM oncall_events WHERE data->'incident'->'incident'->>'id' = $1"#,
        id.0.to_string()
    )
    .fetch_one(&pool)
    .await
    .expect("count");
    let audit = sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM fleet_audit_log WHERE target_incident_id = $1"#,
        id.0
    )
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!((incidents, events, audit), (0, 0, 0));
}

#[tokio::test]
async fn closing_the_last_attached_signal_announces_once_and_leaves_the_incident_open() {
    let Some(pool) = pool().await else {
        return;
    };

    in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let signals = PostgresSignalRepository::new(&tx);
        let incidents = PostgresIncidentRepository::new(&tx);
        let events = PostgresOncallEventRepository::new(&tx);
        let (first, second) = (signal("first"), signal("second"));
        signals.write(first.clone()).await?;
        signals.write(second.clone()).await?;
        let mut with_both = command("two probes");
        with_both.signals = vec![first.id, second.id];
        let id = service
            .open_incident(operator("alice"), with_both, now())
            .await?
            .incident
            .id;

        let closed = signals.close(&first.dedup_key, now()).await?;
        announce_all_signals_closed(&incidents, &events, closed.as_ref(), now()).await?;
        assert_eq!(event_kinds(&tx, id).await, ["incident.opened"]);

        let closed = signals.close(&second.dedup_key, now()).await?;
        announce_all_signals_closed(&incidents, &events, closed.as_ref(), now()).await?;
        let again = signals.close(&second.dedup_key, now()).await?;
        announce_all_signals_closed(&incidents, &events, again.as_ref(), now()).await?;

        assert_eq!(
            event_kinds(&tx, id).await,
            ["incident.opened", "incident.all_signals_closed"]
        );
        assert_eq!(
            timeline_kinds(&tx, id).await,
            ["opened", "all_signals_closed"]
        );
        let stored = incidents.find(id).await?.expect("stored");
        assert_eq!(stored.state, IncidentState::Open);
        assert!(stored.resolved_at.is_none());
        let entries = incidents.timeline(id).await?;
        assert!(entries[1].actor.is_none());
        Ok::<_, CoreError>(())
    })
    .await
    .expect("scenario");
}

#[tokio::test]
async fn a_resolved_incident_hears_nothing_when_its_signals_close() {
    let Some(pool) = pool().await else {
        return;
    };

    in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let signals = PostgresSignalRepository::new(&tx);
        let incidents = PostgresIncidentRepository::new(&tx);
        let events = PostgresOncallEventRepository::new(&tx);
        let probe = signal("probe");
        signals.write(probe.clone()).await?;
        let mut command = command("quick fix");
        command.signals = vec![probe.id];
        let id = service
            .open_incident(operator("alice"), command, now())
            .await?
            .incident
            .id;
        service
            .resolve(operator("alice"), id, text("fixed"), now())
            .await?;

        let closed = signals.close(&probe.dedup_key, now()).await?;
        announce_all_signals_closed(&incidents, &events, closed.as_ref(), now()).await?;

        assert_eq!(
            event_kinds(&tx, id).await,
            ["incident.opened", "incident.resolved"]
        );
        Ok::<_, CoreError>(())
    })
    .await
    .expect("scenario");
}

#[tokio::test]
async fn a_relapse_follows_a_resolved_incident() {
    let Some(pool) = pool().await else {
        return;
    };

    in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let first = open(&service, "first").await.incident.id;
        let refused = service
            .open_incident(
                operator("alice"),
                OpenIncident {
                    follows: Some(first),
                    ..command("too early")
                },
                now(),
            )
            .await;
        assert!(matches!(refused, Err(CoreError::IncidentRefused { .. })));

        service
            .resolve(operator("alice"), first, text("fixed"), now())
            .await?;
        let relapse = service
            .open_incident(
                operator("alice"),
                OpenIncident {
                    follows: Some(first),
                    ..command("again")
                },
                now(),
            )
            .await?;
        assert_eq!(relapse.incident.follows, Some(first));
        Ok::<_, CoreError>(())
    })
    .await
    .expect("scenario");
}

#[tokio::test]
async fn listing_filters_by_state_and_pages_newest_first() {
    let Some(pool) = pool().await else {
        return;
    };

    in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let incidents = PostgresIncidentRepository::new(&tx);
        let earlier = now() - Duration::minutes(2);
        let older = service
            .open_incident(operator("alice"), command("older"), earlier)
            .await?
            .incident
            .id;
        let newer = open(&service, "newer").await.incident.id;
        service
            .resolve(operator("alice"), older, text("fixed"), now())
            .await?;

        let open_ids: Vec<_> = incidents
            .list(IncidentFilter::Open, 100, None)
            .await?
            .incidents
            .iter()
            .map(|incident| incident.id)
            .collect();
        let resolved_ids: Vec<_> = incidents
            .list(IncidentFilter::Resolved, 100, None)
            .await?
            .incidents
            .iter()
            .map(|incident| incident.id)
            .collect();
        assert!(open_ids.contains(&newer) && !open_ids.contains(&older));
        assert!(resolved_ids.contains(&older) && !resolved_ids.contains(&newer));

        let first = incidents.list(IncidentFilter::All, 1, None).await?;
        let cursor = first.next_cursor.clone().expect("another page");
        let second = incidents.list(IncidentFilter::All, 1, Some(cursor)).await?;
        assert_eq!(first.incidents.len(), 1);
        assert_eq!(second.incidents.len(), 1);
        assert_ne!(first.incidents[0].id, second.incidents[0].id);
        assert!(first.incidents[0].opened_at >= second.incidents[0].opened_at);

        assert!(matches!(
            incidents
                .list(IncidentFilter::All, 1, Some("garbage".to_string()))
                .await,
            Err(CoreError::InvalidIncident { .. })
        ));
        Ok::<_, CoreError>(())
    })
    .await
    .expect("scenario");
}

#[tokio::test]
async fn the_discord_link_is_replaced_and_writes_no_event() {
    let Some(pool) = pool().await else {
        return;
    };

    in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let id = open(&service, "linked").await.incident.id;
        let repository = PostgresIncidentRepository::new(&tx);

        let first = DiscordRefs::new("1", "2", None)?;
        let second = DiscordRefs::new("1", "3", Some("4"))?;
        assert!(repository.set_discord_link(id, &first, now()).await?);
        assert!(repository.set_discord_link(id, &second, now()).await?);
        assert!(
            !repository
                .set_discord_link(IncidentId(Uuid::new_v4()), &first, now())
                .await?
        );

        let stored = {
            let mut conn = tx.lock().await;
            sqlx::query_scalar!(
                r#"SELECT refs AS "refs!" FROM incident_links WHERE incident_id = $1"#,
                id.0
            )
            .fetch_all(&mut ***conn)
            .await
            .expect("links")
        };
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0]["message_id"], "3");
        assert_eq!(stored[0]["thread_id"], "4");
        assert_eq!(event_kinds(&tx, id).await, ["incident.opened"]);
        Ok::<_, CoreError>(())
    })
    .await
    .expect("scenario");
}

async fn resolve(service: &Service<'_>, view: &IncidentView, at: DateTime<Utc>) {
    service
        .resolve(operator("alice"), view.incident.id, text("restarted"), at)
        .await
        .expect("resolved");
}

#[tokio::test]
async fn publishing_a_postmortem_is_idempotent_and_refused_while_open() {
    let Some(pool) = pool().await else {
        return;
    };

    in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let view = open(&service, "db down").await;
        let id = view.incident.id;

        let early = service
            .publish_postmortem(operator("alice"), id, None, now())
            .await;
        assert!(matches!(early, Err(CoreError::IncidentRefused { .. })));

        resolve(&service, &view, now()).await;
        let url = PostmortemUrl::from_str("https://wiki.example/pm")?;
        service
            .publish_postmortem(operator("alice"), id, Some(url), now())
            .await?;
        service
            .publish_postmortem(operator("alice"), id, None, now())
            .await?;

        let (published, stored_url) = {
            let mut conn = tx.lock().await;
            let row = sqlx::query!(
                "SELECT postmortem_published_at, postmortem_url FROM incidents WHERE id = $1",
                id.0
            )
            .fetch_one(&mut ***conn)
            .await
            .expect("row");
            (row.postmortem_published_at, row.postmortem_url)
        };
        assert!(published.is_some());
        assert_eq!(stored_url.as_deref(), Some("https://wiki.example/pm"));

        let notes = service
            .get_incident(operator("alice"), id)
            .await?
            .timeline
            .iter()
            .filter(|entry| entry.text.starts_with("Post-mortem publié"))
            .count();
        assert_eq!(notes, 1);
        let audited = {
            let repository = PostgresFleetAuditRepository::new(&tx);
            repository
                .list(None, 500)
                .await?
                .entries
                .iter()
                .filter(|entry| {
                    entry.action == FleetAuditAction::IncidentPostmortemPublished
                        && entry.target == FleetTarget::Incident { id }
                })
                .count()
        };
        assert_eq!(audited, 1);
        Ok::<_, CoreError>(())
    })
    .await
    .expect("scenario");
}

#[tokio::test]
async fn only_resolved_sev1_incidents_without_a_postmortem_are_due() {
    let Some(pool) = pool().await else {
        return;
    };

    in_scratch_tx(&pool, map_err, async |tx| {
        let service = service(&tx);
        let repository = PostgresIncidentRepository::new(&tx);
        let at = now();

        for (title, severity, resolved, published, age) in [
            ("due", Severity::Sev1, true, false, 1),
            ("published", Severity::Sev1, true, true, 1),
            ("sev2", Severity::Sev2, true, false, 1),
            ("still open", Severity::Sev1, false, false, 1),
            ("too old", Severity::Sev1, true, false, 40),
        ] {
            let mut command = command(title);
            command.severity = severity;
            let view = service
                .open_incident(operator("alice"), command, at - Duration::days(age))
                .await?;
            if resolved {
                resolve(&service, &view, at - Duration::days(age)).await;
            }
            if published {
                service
                    .publish_postmortem(operator("alice"), view.incident.id, None, at)
                    .await?;
            }
        }

        let found: Vec<IncidentId> = repository
            .postmortems_due(at - Duration::days(30), 50)
            .await?
            .into_iter()
            .map(|incident| incident.id)
            .collect();
        let titles = {
            let mut titles = Vec::new();
            for id in &found {
                titles.push(
                    repository
                        .find(*id)
                        .await?
                        .expect("found")
                        .title
                        .to_string(),
                );
            }
            titles
        };
        assert!(titles.contains(&"due".to_string()));
        for excluded in ["published", "sev2", "still open", "too old"] {
            assert!(!titles.contains(&excluded.to_string()), "{excluded}");
        }
        Ok::<_, CoreError>(())
    })
    .await
    .expect("scenario");
}
