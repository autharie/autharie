use std::fmt::{self, Write};
use std::str::FromStr;

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    CoreError,
    signals::{Signal, SignalSubject},
};

use super::{IncidentDetail, IncidentState, TimelineEntry, invalid, refused};

const ZERO_WIDTH_SPACE: char = '\u{200B}';
const URL_MAX: usize = 2048;
const AUTHOR_OF_THE_PLATFORM: &str = "Autharie";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Postmortem {
    pub filename: String,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PostmortemUrl(String);

impl PostmortemUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for PostmortemUrl {
    type Err = CoreError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let url = raw.trim();
        let web = url.starts_with("https://") || url.starts_with("http://");
        if !web || url.chars().count() > URL_MAX || url.chars().any(char::is_whitespace) {
            return Err(invalid(format!(
                "a post-mortem url must be an http(s) link of at most {URL_MAX} characters"
            )));
        }
        Ok(Self(url.to_string()))
    }
}

impl fmt::Display for PostmortemUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn postmortem_of(detail: &IncidentDetail, signals: &[Signal]) -> Result<Postmortem, CoreError> {
    let incident = &detail.view.incident;
    if incident.state != IncidentState::Resolved {
        return Err(refused("an open incident has no post-mortem yet"));
    }
    Ok(Postmortem {
        filename: format!("postmortem-{}.md", incident.number.0),
        markdown: render_postmortem(detail, signals),
    })
}

fn neutralise(text: &str) -> String {
    text.replace('@', &format!("@{ZERO_WIDTH_SPACE}"))
}

fn one_line(text: &str) -> String {
    neutralise(&text.lines().collect::<Vec<_>>().join(" "))
}

fn instant(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

fn clock(at: DateTime<Utc>) -> String {
    at.format("%H:%M").to_string()
}

fn span(length: Duration) -> String {
    let minutes = length.num_minutes().max(0);
    format!("{}h{:02}m", minutes / 60, minutes % 60)
}

fn subject(subject: Option<&SignalSubject>) -> String {
    match subject {
        None => "aucun".to_string(),
        Some(SignalSubject::Dataplane { id }) => format!("plan de données {}", id.0),
        Some(SignalSubject::Deployment { id }) => format!("déploiement {}", id.0),
        Some(SignalSubject::Action { id }) => format!("action {id}"),
    }
}

fn who(entry: &TimelineEntry) -> String {
    match (&entry.source, &entry.actor) {
        (Some(source), _) => format!(
            "{} (Discord, {})",
            neutralise(&source.author),
            clock(source.written_at)
        ),
        (None, Some(actor)) => neutralise(actor.as_str()),
        (None, None) => AUTHOR_OF_THE_PLATFORM.to_string(),
    }
}

pub fn render_postmortem(detail: &IncidentDetail, signals: &[Signal]) -> String {
    let incident = &detail.view.incident;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Post-mortem {} · {}\n",
        incident.number,
        neutralise(incident.title.as_str())
    );

    let _ = writeln!(out, "## Résumé\n");
    let summary = incident
        .resolution
        .as_ref()
        .map(|text| neutralise(text.as_str()))
        .unwrap_or_default();
    let _ = writeln!(out, "{summary}\n");

    let _ = writeln!(out, "## Impact\n");
    let _ = writeln!(out, "- Sévérité : {}", incident.severity.label());
    let _ = writeln!(out, "- Sujet : {}", subject(incident.subject.as_ref()));
    let _ = writeln!(out, "- Ouvert : {}", instant(incident.opened_at));
    match incident.acknowledged_at {
        Some(at) => {
            let _ = writeln!(out, "- Pris en charge : {}", instant(at));
        }
        None => {
            let _ = writeln!(out, "- Pris en charge : jamais");
        }
    }
    if let Some(at) = incident.resolved_at {
        let _ = writeln!(out, "- Résolu : {}", instant(at));
        let _ = writeln!(out, "- Durée : {}", span(at - incident.opened_at));
    }
    match incident.acknowledged_at {
        Some(at) => {
            let _ = writeln!(
                out,
                "- Délai de prise en charge : {}",
                span(at - incident.opened_at)
            );
        }
        None => {
            let _ = writeln!(out, "- Délai de prise en charge : aucun");
        }
    }

    let _ = writeln!(out, "\n## Chronologie\n");
    for entry in &detail.timeline {
        let _ = writeln!(
            out,
            "- {} UTC · {} · {}",
            clock(entry.at),
            who(entry),
            one_line(&entry.text)
        );
    }

    let _ = writeln!(out, "\n## Signals rattachés\n");
    if signals.is_empty() {
        let _ = writeln!(out, "Aucun.");
    }
    for signal in signals {
        let closed = signal.closed_at.map_or_else(
            || "encore ouvert".to_string(),
            |at| format!("fermé {}", instant(at)),
        );
        let _ = writeln!(
            out,
            "- {} · {} · ouvert {} · {}",
            signal.kind,
            one_line(&signal.message),
            instant(signal.opened_at),
            closed
        );
    }

    let _ = write!(out, "\n## Cause\n\n## Ce qui a marché\n\n## Actions\n");
    out
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use crate::{
        dataplane::value_objects::DataPlaneId,
        incidents::{
            Incident, IncidentId, IncidentLinks, IncidentNumber, IncidentText, IncidentTitle,
            IncidentView, NewIncident, NoteSource, Severity, TimelineKind,
        },
        oncall::links::OperatorSubject,
        signals::{SignalId, SignalKind},
    };

    use super::*;

    fn utc(raw: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(raw)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn who_is(name: &str) -> OperatorSubject {
        OperatorSubject::from_str(name).unwrap()
    }

    fn signal() -> Signal {
        let mut signal = Signal::open(
            SignalId(Uuid::nil()),
            SignalKind::DataplaneHeartbeatStale,
            SignalSubject::Dataplane {
                id: DataPlaneId(Uuid::nil()),
            },
            "dp".to_string(),
            "Heartbeat lost on @everyone".to_string(),
            utc("2026-12-20T13:58:00Z"),
        );
        signal.closed_at = Some(utc("2026-12-20T15:10:00Z"));
        signal
    }

    fn incident(resolved: bool) -> Incident {
        let new = NewIncident::new(
            IncidentId(Uuid::nil()),
            IncidentTitle::from_str("Heartbeat lost").unwrap(),
            Severity::Sev1,
            utc("2026-12-20T14:00:00Z"),
        )
        .about(Some(SignalSubject::Dataplane {
            id: DataPlaneId(Uuid::nil()),
        }));
        let mut incident = new.into_incident(IncidentNumber(7));
        if resolved {
            incident
                .take(who_is("alice"), utc("2026-12-20T14:07:00Z"))
                .unwrap();
            incident
                .resolve(
                    IncidentText::from_str("Restarted the agent, ping @everyone").unwrap(),
                    utc("2026-12-20T15:05:00Z"),
                )
                .unwrap();
        }
        incident
    }

    fn entry(at: &str, actor: Option<&str>, kind: TimelineKind, text: &str) -> TimelineEntry {
        TimelineEntry::record(
            IncidentId(Uuid::nil()),
            utc(at),
            actor.map(who_is),
            kind,
            text.to_string(),
        )
    }

    fn detail(incident: Incident) -> IncidentDetail {
        let timeline = vec![
            entry(
                "2026-12-20T14:00:00Z",
                Some("alice"),
                TimelineKind::Opened,
                "Incident ouvert en SEV1",
            ),
            entry(
                "2026-12-20T14:07:00Z",
                Some("alice"),
                TimelineKind::Taken,
                "Pris en charge",
            ),
            entry(
                "2026-12-20T14:30:00Z",
                Some("alice"),
                TimelineKind::Note,
                "Agent restarted\nstill failing @everyone",
            )
            .copied_from(Some(
                NoteSource::new("bob", utc("2026-12-20T14:29:00Z")).unwrap(),
            )),
            entry(
                "2026-12-20T15:05:00Z",
                None,
                TimelineKind::AllSignalsClosed,
                "Tous les signals rattachés sont fermés",
            ),
        ];
        IncidentDetail {
            view: IncidentView {
                incident,
                links: IncidentLinks::default(),
                actions: Vec::new(),
            },
            timeline,
        }
    }

    #[test]
    fn the_draft_is_the_whole_record_in_order() {
        let markdown = render_postmortem(&detail(incident(true)), &[signal()]);

        let expected = "\
# Post-mortem #7 · Heartbeat lost

## Résumé

Restarted the agent, ping @\u{200B}everyone

## Impact

- Sévérité : SEV1 · clients touchés
- Sujet : plan de données 00000000-0000-0000-0000-000000000000
- Ouvert : 2026-12-20 14:00 UTC
- Pris en charge : 2026-12-20 14:07 UTC
- Résolu : 2026-12-20 15:05 UTC
- Durée : 1h05m
- Délai de prise en charge : 0h07m

## Chronologie

- 14:00 UTC · alice · Incident ouvert en SEV1
- 14:07 UTC · alice · Pris en charge
- 14:30 UTC · bob (Discord, 14:29) · Agent restarted still failing @\u{200B}everyone
- 15:05 UTC · Autharie · Tous les signals rattachés sont fermés

## Signals rattachés

- dataplane.heartbeat_stale · Heartbeat lost on @\u{200B}everyone · ouvert 2026-12-20 13:58 UTC · fermé 2026-12-20 15:10 UTC

## Cause

## Ce qui a marché

## Actions
";
        assert_eq!(markdown, expected);
    }

    #[test]
    fn no_raw_mention_survives() {
        let markdown = render_postmortem(&detail(incident(true)), &[signal()]);

        assert!(!markdown.contains("@everyone"));
    }

    #[test]
    fn an_incident_nobody_took_has_no_acknowledgement() {
        let mut open = incident(false);
        open.resolve(
            IncidentText::from_str("self healed").unwrap(),
            utc("2026-12-20T14:10:00Z"),
        )
        .unwrap();

        let markdown = render_postmortem(&detail(open), &[]);

        assert!(markdown.contains("- Pris en charge : jamais"));
        assert!(markdown.contains("- Délai de prise en charge : aucun"));
        assert!(markdown.contains("## Signals rattachés\n\nAucun."));
    }

    #[test]
    fn a_url_is_an_http_link_without_spaces() {
        assert!(PostmortemUrl::from_str("https://wiki.example/pm-7").is_ok());
        assert!(PostmortemUrl::from_str("ftp://wiki.example").is_err());
        assert!(PostmortemUrl::from_str("https://wiki.example/a b").is_err());
        assert!(PostmortemUrl::from_str(&format!("https://{}", "a".repeat(2048))[..]).is_err());
    }

    #[test]
    fn an_open_incident_is_refused() {
        assert!(matches!(
            postmortem_of(&detail(incident(false)), &[]),
            Err(CoreError::IncidentRefused { .. })
        ));
    }

    #[test]
    fn a_resolved_incident_yields_a_numbered_file() {
        let postmortem = postmortem_of(&detail(incident(true)), &[]).unwrap();

        assert_eq!(postmortem.filename, "postmortem-7.md");
        assert!(postmortem.markdown.starts_with("# Post-mortem #7 · "));
    }
}
