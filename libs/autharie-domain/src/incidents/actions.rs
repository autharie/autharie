use crate::{
    CoreError,
    oncall::actions::{
        ActionForm, ActionMethod, ActionStyle, FieldOption, FormField, OPTION_LIMIT, OfferedAction,
    },
    signals::Signal,
};

use super::{Incident, Severity};

const TITLE_LENGTH: u16 = 100;
const TEXT_LENGTH: u16 = 2000;
const OPTION_LABEL_LENGTH: usize = 100;

fn severity_field() -> Result<FormField, CoreError> {
    FormField::select(
        "severity",
        "Sévérité",
        Severity::ALL
            .into_iter()
            .map(|severity| FieldOption::new(severity.as_str(), severity.label()))
            .collect(),
    )
}

pub fn incident_actions(incident: &Incident) -> Result<Vec<OfferedAction>, CoreError> {
    if incident.is_resolved() {
        return Ok(Vec::new());
    }
    let base = format!("/platform/incidents/{}", incident.id.0);

    Ok(vec![
        OfferedAction::new(
            "incident.take",
            "Je prends",
            ActionStyle::Primary,
            ActionMethod::Post,
            format!("{base}/take"),
        )?,
        OfferedAction::new(
            "incident.severity",
            "Changer la sévérité",
            ActionStyle::Secondary,
            ActionMethod::Post,
            format!("{base}/severity"),
        )?
        .with_form(ActionForm::new(
            "Changer la sévérité",
            vec![severity_field()?],
        )?),
        OfferedAction::new(
            "incident.note",
            "Ajouter une note",
            ActionStyle::Secondary,
            ActionMethod::Post,
            format!("{base}/notes"),
        )?
        .with_form(ActionForm::new(
            "Ajouter une note",
            vec![FormField::paragraph("text", "Note", TEXT_LENGTH)?],
        )?),
        OfferedAction::new(
            "incident.resolve",
            "Résoudre",
            ActionStyle::Success,
            ActionMethod::Post,
            format!("{base}/resolve"),
        )?
        .with_form(ActionForm::new(
            "Résoudre l'incident",
            vec![FormField::paragraph("summary", "Résumé", TEXT_LENGTH)?],
        )?),
    ])
}

fn incident_option(incident: &Incident) -> FieldOption {
    let label: String = format!("{} {}", incident.number, incident.title)
        .chars()
        .take(OPTION_LABEL_LENGTH)
        .collect();
    FieldOption::new(incident.id.0.to_string(), label)
}

pub fn signal_actions(
    signal: &Signal,
    open_incidents: &[Incident],
) -> Result<Vec<OfferedAction>, CoreError> {
    if signal.closed_at.is_some() {
        return Ok(Vec::new());
    }
    let base = format!("/platform/signals/{}", signal.id.0);

    let mut actions = vec![
        OfferedAction::new(
            "incident.open_from_signal",
            "Ouvrir un incident",
            ActionStyle::Danger,
            ActionMethod::Post,
            format!("{base}/incident"),
        )?
        .with_form(ActionForm::new(
            "Ouvrir un incident",
            vec![
                FormField::short("title", "Titre", TITLE_LENGTH)?,
                severity_field()?,
            ],
        )?),
    ];

    let mut recent: Vec<&Incident> = open_incidents
        .iter()
        .filter(|incident| !incident.is_resolved())
        .collect();
    recent.sort_by_key(|incident| std::cmp::Reverse((incident.opened_at, incident.number)));
    let options: Vec<FieldOption> = recent
        .into_iter()
        .take(OPTION_LIMIT)
        .map(incident_option)
        .collect();

    if !options.is_empty() {
        actions.push(
            OfferedAction::new(
                "incident.attach_signal",
                "Rattacher à un incident",
                ActionStyle::Secondary,
                ActionMethod::Post,
                format!("{base}/attach"),
            )?
            .with_form(ActionForm::new(
                "Rattacher à un incident",
                vec![FormField::select("incident_id", "Incident", options)?],
            )?),
        );
    }

    Ok(actions)
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Duration, Utc};
    use serde_json::json;
    use std::str::FromStr;
    use uuid::Uuid;

    use crate::{
        dataplane::value_objects::DataPlaneId,
        incidents::{IncidentId, IncidentNumber, IncidentText, IncidentTitle, NewIncident},
        oncall::links::OperatorSubject,
        signals::{SignalId, SignalKind, SignalSubject},
    };

    use super::*;

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-20T14:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn incident(number: i64, title: &str, minutes: i64) -> Incident {
        NewIncident::new(
            IncidentId(Uuid::new_v4()),
            IncidentTitle::from_str(title).unwrap(),
            Severity::Sev2,
            at() + Duration::minutes(minutes),
        )
        .into_incident(IncidentNumber(number))
    }

    fn signal() -> Signal {
        Signal::open(
            SignalId(Uuid::new_v4()),
            SignalKind::DataplaneHeartbeatStale,
            SignalSubject::Dataplane {
                id: DataPlaneId(Uuid::new_v4()),
            },
            "key".to_string(),
            "stale".to_string(),
            at(),
        )
    }

    fn ids(actions: &[OfferedAction]) -> Vec<&str> {
        actions.iter().map(OfferedAction::id).collect()
    }

    #[test]
    fn an_open_incident_offers_take_severity_note_and_resolve() {
        let incident = incident(7, "db", 0);

        let actions = incident_actions(&incident).unwrap();

        assert_eq!(
            ids(&actions),
            [
                "incident.take",
                "incident.severity",
                "incident.note",
                "incident.resolve"
            ]
        );
        assert_eq!(
            actions[0].path(),
            format!("/platform/incidents/{}/take", incident.id.0)
        );
        assert!(actions[0].form().is_none());
    }

    #[test]
    fn an_acknowledged_incident_still_offers_the_same_actions() {
        let mut incident = incident(7, "db", 0);
        incident
            .take(OperatorSubject::from_str("alice").unwrap(), at())
            .unwrap();

        assert_eq!(incident_actions(&incident).unwrap().len(), 4);
    }

    #[test]
    fn a_resolved_incident_offers_nothing() {
        let mut incident = incident(7, "db", 0);
        incident
            .resolve(IncidentText::from_str("fixed").unwrap(), at())
            .unwrap();

        assert!(incident_actions(&incident).unwrap().is_empty());
    }

    #[test]
    fn the_forms_ask_for_what_the_routes_read() {
        let incident = incident(7, "db", 0);
        let value = serde_json::to_value(incident_actions(&incident).unwrap()).unwrap();

        assert_eq!(value[1]["form"]["fields"][0]["name"], "severity");
        assert_eq!(value[1]["form"]["fields"][0]["kind"], "select");
        assert_eq!(
            value[1]["form"]["fields"][0]["options"][0],
            json!({ "value": "sev1", "label": "SEV1 · clients touchés" })
        );
        assert_eq!(value[2]["form"]["fields"][0]["name"], "text");
        assert_eq!(value[2]["form"]["fields"][0]["max_length"], 2000);
        assert_eq!(value[3]["form"]["fields"][0]["name"], "summary");
        assert_eq!(value[3]["style"], "success");
        assert_eq!(value[0]["style"], "primary");
        assert_eq!(value[0]["method"], "POST");
    }

    #[test]
    fn an_open_signal_offers_to_open_an_incident_and_nothing_else_when_none_is_open() {
        let signal = signal();

        let actions = signal_actions(&signal, &[]).unwrap();

        assert_eq!(ids(&actions), ["incident.open_from_signal"]);
        assert_eq!(
            actions[0].path(),
            format!("/platform/signals/{}/incident", signal.id.0)
        );
        let names: Vec<&str> = actions[0]
            .form()
            .unwrap()
            .fields()
            .iter()
            .map(FormField::name)
            .collect();
        assert_eq!(names, ["title", "severity"]);
    }

    #[test]
    fn an_open_signal_offers_to_attach_once_an_incident_is_open() {
        let signal = signal();
        let open = [incident(7, "db", 0)];

        let actions = signal_actions(&signal, &open).unwrap();

        assert_eq!(
            ids(&actions),
            ["incident.open_from_signal", "incident.attach_signal"]
        );
        let value = serde_json::to_value(&actions[1]).unwrap();
        assert_eq!(value["form"]["fields"][0]["name"], "incident_id");
        assert_eq!(value["form"]["fields"][0]["options"][0]["label"], "#7 db");
        assert_eq!(
            value["form"]["fields"][0]["options"][0]["value"],
            open[0].id.0.to_string()
        );
    }

    #[test]
    fn a_closed_signal_offers_nothing() {
        let mut signal = signal();
        signal.closed_at = Some(at());

        assert!(
            signal_actions(&signal, &[incident(1, "db", 0)])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn at_most_twenty_five_of_the_most_recent_incidents_are_offered() {
        let open: Vec<Incident> = (1..=30)
            .map(|number| incident(number, "db", number))
            .collect();

        let actions = signal_actions(&signal(), &open).unwrap();
        let value = serde_json::to_value(&actions[1]).unwrap();
        let options = value["form"]["fields"][0]["options"].as_array().unwrap();

        assert_eq!(options.len(), 25);
        assert_eq!(options[0]["label"], "#30 db");
        assert_eq!(options[24]["label"], "#6 db");
    }

    #[test]
    fn an_option_label_is_cut_at_a_hundred_characters() {
        let long = "x".repeat(100);
        let open = [incident(12, &long, 0)];

        let actions = signal_actions(&signal(), &open).unwrap();
        let value = serde_json::to_value(&actions[1]).unwrap();
        let label = value["form"]["fields"][0]["options"][0]["label"]
            .as_str()
            .unwrap();

        assert_eq!(label.chars().count(), 100);
        assert!(label.starts_with("#12 xxx"));
    }

    #[test]
    fn a_resolved_incident_is_never_offered_as_a_target() {
        let mut done = incident(1, "db", 0);
        done.resolve(IncidentText::from_str("ok").unwrap(), at())
            .unwrap();

        let actions = signal_actions(&signal(), &[done]).unwrap();

        assert_eq!(ids(&actions), ["incident.open_from_signal"]);
    }
}
