use chrono::Duration;
use std::str::FromStr;

use super::*;

fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

fn sub(name: &str) -> OperatorSubject {
    OperatorSubject::from_str(name).unwrap()
}

const PARIS: Tz = chrono_tz::Europe::Paris;

fn current(secondary: Option<&str>) -> Current {
    Current {
        primary: sub("alice"),
        secondary: secondary.map(sub),
        shift_ends_at: utc("2027-03-08T09:00:00Z"),
    }
}

fn page() -> Page {
    Page::open(
        PageId(Uuid::nil()),
        PageReason::Signal(SignalId(Uuid::nil())),
        vec![sub("alice")],
        Some(utc("2027-03-02T10:05:00Z")),
        utc("2027-03-02T10:00:00Z"),
    )
}

fn quiet_or_not(urgency: Urgency, at: &str) -> Opening {
    let at = utc(at);
    opening(urgency, at, at, PARIS)
}

#[test]
fn a_critical_reason_escalates_after_five_minutes() {
    let now = utc("2027-03-02T10:00:00Z");

    assert_eq!(
        opening(Urgency::Critical, now, now, PARIS),
        Opening::Page {
            escalate_at: Some(now + Duration::minutes(5))
        }
    );
}

#[test]
fn a_standard_reason_escalates_after_fifteen_minutes() {
    let now = utc("2027-03-02T10:00:00Z");

    assert_eq!(
        opening(Urgency::Standard, now, now, PARIS),
        Opening::Page {
            escalate_at: Some(now + Duration::minutes(15))
        }
    );
}

#[test]
fn critical_and_standard_reasons_page_at_night_too() {
    for urgency in [Urgency::Critical, Urgency::Standard] {
        assert!(matches!(
            quiet_or_not(urgency, "2027-03-02T02:00:00Z"),
            Opening::Page { .. }
        ));
    }
}

#[test]
fn a_minor_reason_is_paged_by_day_and_never_escalates() {
    let paged = Opening::Page { escalate_at: None };

    assert_eq!(quiet_or_not(Urgency::Minor, "2027-03-02T20:59:00Z"), paged);
    assert_eq!(quiet_or_not(Urgency::Minor, "2027-03-02T07:00:00Z"), paged);
}

#[test]
fn a_minor_reason_is_quiet_from_22_to_08_local() {
    assert_eq!(
        quiet_or_not(Urgency::Minor, "2027-03-02T21:00:00Z"),
        Opening::Quiet
    );
    assert_eq!(
        quiet_or_not(Urgency::Minor, "2027-03-02T06:59:00Z"),
        Opening::Quiet
    );
}

#[test]
fn the_night_follows_the_summer_time_change() {
    let paged = Opening::Page { escalate_at: None };

    assert_eq!(quiet_or_not(Urgency::Minor, "2027-03-29T19:59:00Z"), paged);
    assert_eq!(
        quiet_or_not(Urgency::Minor, "2027-03-29T20:00:00Z"),
        Opening::Quiet
    );
    assert_eq!(
        quiet_or_not(Urgency::Minor, "2027-03-29T05:59:00Z"),
        Opening::Quiet
    );
    assert_eq!(quiet_or_not(Urgency::Minor, "2027-03-29T06:00:00Z"), paged);
}

#[test]
fn the_night_window_runs_from_22_to_08_local() {
    assert_eq!(
        night_window(utc("2027-03-29T08:00:00Z"), PARIS),
        (utc("2027-03-28T20:00:00Z"), utc("2027-03-29T06:00:00Z"))
    );
}

#[test]
fn the_night_window_is_cut_at_now_while_the_night_lasts() {
    assert_eq!(
        night_window(utc("2027-03-02T23:30:00Z"), PARIS),
        (utc("2027-03-02T21:00:00Z"), utc("2027-03-02T23:30:00Z"))
    );
    assert_eq!(
        night_window(utc("2027-03-02T03:00:00Z"), PARIS),
        (utc("2027-03-01T21:00:00Z"), utc("2027-03-02T03:00:00Z"))
    );
}

#[test]
fn the_first_level_pages_the_primary_alone() {
    assert_eq!(
        PageLevel::Primary.targets(&current(Some("bob"))),
        vec![sub("alice")]
    );
}

#[test]
fn the_second_level_adds_the_secondary() {
    assert_eq!(
        PageLevel::WithSecondary.targets(&current(Some("bob"))),
        vec![sub("alice"), sub("bob")]
    );
    assert_eq!(
        PageLevel::WithSecondary.targets(&current(None)),
        vec![sub("alice")]
    );
}

#[test]
fn a_page_walks_the_three_levels_then_stops() {
    let mut page = page();
    let now = utc("2027-03-02T10:05:00Z");

    page.escalate(Urgency::Critical, &current(Some("bob")), now)
        .unwrap();
    assert_eq!(page.level, PageLevel::WithSecondary);
    assert_eq!(page.escalate_at, Some(now + Duration::minutes(5)));
    assert_eq!(page.targets, vec![sub("alice"), sub("bob")]);

    page.escalate(Urgency::Critical, &current(Some("bob")), now)
        .unwrap();
    assert_eq!(page.level, PageLevel::Escalation);
    assert_eq!(page.escalate_at, None);

    assert!(
        page.escalate(Urgency::Critical, &current(Some("bob")), now)
            .is_err()
    );
}

#[test]
fn an_acknowledged_page_is_never_due_and_does_not_escalate() {
    let mut page = page();
    let due = utc("2027-03-02T10:05:00Z");
    assert!(page.is_due(due));

    assert!(page.acknowledge(Some(sub("alice")), utc("2027-03-02T10:01:00Z")));

    assert!(!page.is_due(due));
    assert!(
        page.escalate(Urgency::Critical, &current(None), due)
            .is_err()
    );
}

#[test]
fn acknowledging_twice_changes_nothing() {
    let mut page = page();
    let first = utc("2027-03-02T10:01:00Z");
    page.acknowledge(Some(sub("alice")), first);

    assert!(!page.acknowledge(Some(sub("bob")), first + Duration::minutes(1)));
    assert_eq!(page.acknowledged_by, Some(sub("alice")));
    assert_eq!(page.acknowledged_at, Some(first));
}

#[test]
fn an_open_page_offers_to_acknowledge_and_an_acknowledged_one_offers_nothing() {
    let mut page = page();
    let actions = page_actions(&page).unwrap();

    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].id(), "oncall.page_ack");
    assert_eq!(actions[0].method(), ActionMethod::Post);
    assert_eq!(
        actions[0].path(),
        "/platform/oncall/pages/00000000-0000-0000-0000-000000000000/ack"
    );

    page.acknowledge(None, utc("2027-03-02T10:01:00Z"));
    assert!(page_actions(&page).unwrap().is_empty());
}

#[test]
fn a_level_is_one_to_three() {
    assert!(PageLevel::try_from(0).is_err());
    assert_eq!(PageLevel::try_from(2).unwrap(), PageLevel::WithSecondary);
    assert!(PageLevel::try_from(4).is_err());
}
