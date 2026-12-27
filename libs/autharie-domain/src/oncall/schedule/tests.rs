use chrono::NaiveDate;
use serde_json::json;
use std::str::FromStr;

use super::*;

pub fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

pub fn sub(name: &str) -> OperatorSubject {
    OperatorSubject::from_str(name).unwrap()
}

pub fn rotation_of(names: &[&str], starts_on: &str) -> Rotation {
    Rotation::new(
        names.iter().map(|name| sub(name)).collect(),
        ShiftDays::try_from(7).unwrap(),
        Handover::parse("monday", "10:00", "Europe/Paris").unwrap(),
        NaiveDate::parse_from_str(starts_on, "%Y-%m-%d").unwrap(),
    )
    .unwrap()
}

fn trio() -> Rotation {
    rotation_of(&["alice", "bob", "carol"], "2027-03-01")
}

fn replacement(role: Role, who: &str, from: &str, to: &str) -> Override {
    Override::new(
        OverrideId(Uuid::new_v4()),
        role,
        sub(who),
        utc(from),
        utc(to),
        None,
        sub("admin"),
    )
    .unwrap()
}

#[test]
fn handover_stays_at_ten_local_across_the_march_change() {
    let rotation = trio();

    assert_eq!(
        rotation.shift(0).unwrap().starts_at,
        utc("2027-03-01T09:00:00Z")
    );
    assert_eq!(
        rotation.shift(3).unwrap().starts_at,
        utc("2027-03-22T09:00:00Z")
    );
    assert_eq!(
        rotation.shift(3).unwrap().ends_at,
        utc("2027-03-29T08:00:00Z")
    );
    assert_eq!(
        rotation.shift(4).unwrap().starts_at,
        utc("2027-03-29T08:00:00Z")
    );
}

#[test]
fn an_instant_belongs_to_the_shift_it_falls_in_around_the_change() {
    let rotation = trio();

    assert_eq!(
        rotation
            .shift_at(utc("2027-03-28T23:00:00Z"))
            .unwrap()
            .index,
        3
    );
    assert_eq!(
        rotation
            .shift_at(utc("2027-03-29T07:59:59Z"))
            .unwrap()
            .index,
        3
    );
    assert_eq!(
        rotation
            .shift_at(utc("2027-03-29T08:00:00Z"))
            .unwrap()
            .index,
        4
    );
}

#[test]
fn the_rotation_reaches_back_before_its_first_handover() {
    let rotation = trio();
    let shift = rotation.shift_at(utc("2027-02-23T12:00:00Z")).unwrap();

    assert_eq!(shift.index, -1);
    assert_eq!(rotation.member_for(Role::Primary, -1), Some(&sub("carol")));
    assert_eq!(
        rotation.member_for(Role::Secondary, -1),
        Some(&sub("alice"))
    );
}

#[test]
fn the_first_handover_is_the_first_matching_weekday_from_the_start_date() {
    let rotation = rotation_of(&["alice", "bob"], "2027-03-03");

    assert_eq!(
        rotation.shift(0).unwrap().starts_at,
        utc("2027-03-08T09:00:00Z")
    );
}

#[test]
fn primary_and_secondary_follow_the_members_in_order() {
    let rotation = trio();

    assert_eq!(rotation.member_for(Role::Primary, 0), Some(&sub("alice")));
    assert_eq!(rotation.member_for(Role::Secondary, 0), Some(&sub("bob")));
    assert_eq!(rotation.member_for(Role::Primary, 2), Some(&sub("carol")));
    assert_eq!(rotation.member_for(Role::Secondary, 2), Some(&sub("alice")));
}

#[test]
fn one_member_is_primary_with_no_secondary() {
    let rotation = rotation_of(&["alice"], "2027-03-01");
    let roster = Roster::new(&rotation, &[]);
    let current = roster.now(utc("2027-03-10T12:00:00Z")).unwrap();

    assert_eq!(current.primary, sub("alice"));
    assert_eq!(current.secondary, None);
    assert_eq!(current.shift_ends_at, utc("2027-03-15T09:00:00Z"));
}

#[test]
fn a_rotation_needs_distinct_members_within_bounds() {
    let build = |names: Vec<OperatorSubject>| {
        Rotation::new(
            names,
            ShiftDays::try_from(7).unwrap(),
            Handover::parse("monday", "10:00", "Europe/Paris").unwrap(),
            NaiveDate::from_ymd_opt(2027, 3, 1).unwrap(),
        )
    };

    assert!(build(Vec::new()).is_err());
    assert!(build(vec![sub("alice"), sub("alice")]).is_err());
    assert!(build((0..21).map(|i| sub(&format!("op-{i}"))).collect()).is_err());
    assert!(build((0..20).map(|i| sub(&format!("op-{i}"))).collect()).is_ok());
}

#[test]
fn shift_length_and_handover_are_bounded() {
    assert!(ShiftDays::try_from(0).is_err());
    assert!(ShiftDays::try_from(29).is_err());
    assert!(ShiftDays::try_from(28).is_ok());
    assert!(Handover::parse("monday", "10:00:30", "Europe/Paris").is_err());
    assert!(Handover::parse("monday", "10:00", "Mars/Olympus").is_err());
    assert!(Handover::parse("someday", "10:00", "Europe/Paris").is_err());
}

#[test]
fn an_override_replaces_the_primary_only_during_its_period() {
    let rotation = trio();
    let overrides = [replacement(
        Role::Primary,
        "carol",
        "2027-03-02T12:00:00Z",
        "2027-03-03T12:00:00Z",
    )];
    let roster = Roster::new(&rotation, &overrides);

    assert_eq!(
        roster
            .holder(Role::Primary, utc("2027-03-02T13:00:00Z"))
            .unwrap(),
        Some((&sub("carol"), Source::Override))
    );
    assert_eq!(
        roster
            .holder(Role::Primary, utc("2027-03-03T13:00:00Z"))
            .unwrap(),
        Some((&sub("alice"), Source::Rotation))
    );
    assert_eq!(
        roster
            .holder(Role::Secondary, utc("2027-03-02T13:00:00Z"))
            .unwrap(),
        Some((&sub("bob"), Source::Rotation))
    );
}

#[test]
fn segments_split_around_an_override_and_merge_the_rest() {
    let rotation = trio();
    let overrides = [replacement(
        Role::Primary,
        "carol",
        "2027-03-02T12:00:00Z",
        "2027-03-03T12:00:00Z",
    )];
    let segments = Roster::new(&rotation, &overrides)
        .segments(utc("2027-03-01T09:00:00Z"), utc("2027-03-15T09:00:00Z"))
        .unwrap();

    let primary: Vec<_> = segments
        .iter()
        .filter(|s| s.role == Role::Primary)
        .map(|s| (s.subject.as_str(), s.starts_at, s.ends_at, s.source))
        .collect();
    assert_eq!(
        primary,
        vec![
            (
                "alice",
                utc("2027-03-01T09:00:00Z"),
                utc("2027-03-02T12:00:00Z"),
                Source::Rotation
            ),
            (
                "carol",
                utc("2027-03-02T12:00:00Z"),
                utc("2027-03-03T12:00:00Z"),
                Source::Override
            ),
            (
                "alice",
                utc("2027-03-03T12:00:00Z"),
                utc("2027-03-08T09:00:00Z"),
                Source::Rotation
            ),
            (
                "bob",
                utc("2027-03-08T09:00:00Z"),
                utc("2027-03-15T09:00:00Z"),
                Source::Rotation
            ),
        ]
    );
    let secondary = segments
        .iter()
        .filter(|s| s.role == Role::Secondary)
        .count();
    assert_eq!(secondary, 2);
}

#[test]
fn every_instant_of_a_window_has_a_primary() {
    let rotation = trio();
    let segments = Roster::new(&rotation, &[])
        .segments(utc("2027-03-20T00:00:00Z"), utc("2027-04-05T00:00:00Z"))
        .unwrap();
    let primary: Vec<_> = segments
        .iter()
        .filter(|s| s.role == Role::Primary)
        .collect();

    assert_eq!(
        primary.first().unwrap().starts_at,
        utc("2027-03-20T00:00:00Z")
    );
    assert_eq!(primary.last().unwrap().ends_at, utc("2027-04-05T00:00:00Z"));
    for pair in primary.windows(2) {
        assert_eq!(pair[0].ends_at, pair[1].starts_at);
    }
}

#[test]
fn two_overrides_of_one_role_cannot_overlap() {
    let rotation = trio();
    let first = replacement(
        Role::Primary,
        "carol",
        "2027-03-02T12:00:00Z",
        "2027-03-03T12:00:00Z",
    );
    let overlapping = replacement(
        Role::Primary,
        "carol",
        "2027-03-03T00:00:00Z",
        "2027-03-04T00:00:00Z",
    );
    let touching = replacement(
        Role::Primary,
        "carol",
        "2027-03-03T12:00:00Z",
        "2027-03-04T00:00:00Z",
    );

    assert!(matches!(
        check_new_override(&rotation, std::slice::from_ref(&first), &overlapping),
        Err(CoreError::ScheduleRefused { .. })
    ));
    assert!(check_new_override(&rotation, std::slice::from_ref(&first), &touching).is_ok());
}

#[test]
fn primary_and_secondary_are_never_the_same_person() {
    let rotation = trio();
    let same_as_secondary = replacement(
        Role::Primary,
        "bob",
        "2027-03-02T12:00:00Z",
        "2027-03-03T12:00:00Z",
    );
    let secondary_override = replacement(
        Role::Secondary,
        "carol",
        "2027-03-02T12:00:00Z",
        "2027-03-03T12:00:00Z",
    );
    let primary_override = replacement(
        Role::Primary,
        "carol",
        "2027-03-02T12:00:00Z",
        "2027-03-03T12:00:00Z",
    );

    assert!(matches!(
        check_new_override(&rotation, &[], &same_as_secondary),
        Err(CoreError::ScheduleRefused { .. })
    ));
    assert!(check_new_override(&rotation, &[], &secondary_override).is_ok());
    assert!(matches!(
        check_new_override(
            &rotation,
            std::slice::from_ref(&secondary_override),
            &primary_override
        ),
        Err(CoreError::ScheduleRefused { .. })
    ));
}

#[test]
fn removing_an_override_cannot_leave_one_person_in_both_roles() {
    let rotation = trio();
    let primary = replacement(
        Role::Primary,
        "carol",
        "2027-03-02T12:00:00Z",
        "2027-03-03T12:00:00Z",
    );
    let secondary = replacement(
        Role::Secondary,
        "alice",
        "2027-03-02T12:00:00Z",
        "2027-03-03T12:00:00Z",
    );
    let both = [primary.clone(), secondary.clone()];

    assert!(matches!(
        check_removal(&rotation, &both, &primary),
        Err(CoreError::ScheduleRefused { .. })
    ));
    assert!(check_removal(&rotation, &both, &secondary).is_ok());
}

#[test]
fn an_override_is_bounded() {
    let make = |from: &str, to: &str, reason: Option<&str>| {
        Override::new(
            OverrideId(Uuid::new_v4()),
            Role::Primary,
            sub("carol"),
            utc(from),
            utc(to),
            reason,
            sub("admin"),
        )
    };

    assert!(make("2027-03-02T12:00:00Z", "2027-03-02T12:00:00Z", None).is_err());
    assert!(make("2027-03-02T12:00:00Z", "2027-05-01T12:00:00Z", None).is_err());
    assert!(make("2027-03-02T12:00:00Z", "2027-04-27T12:00:00Z", None).is_ok());
    let long = "x".repeat(201);
    assert!(make("2027-03-02T12:00:00Z", "2027-03-03T12:00:00Z", Some(&long)).is_err());
    let blank = make("2027-03-02T12:00:00Z", "2027-03-03T12:00:00Z", Some("  ")).unwrap();
    assert_eq!(blank.reason, None);
}

fn pending(requester: &str, target: &str) -> Swap {
    Swap::request(
        SwapId(Uuid::new_v4()),
        Role::Primary,
        utc("2027-03-08T09:00:00Z"),
        sub(requester),
        sub(target),
        utc("2027-03-02T10:00:00Z"),
    )
    .unwrap()
}

#[test]
fn only_the_target_decides_a_swap() {
    let mut swap = pending("bob", "alice");
    let now = utc("2027-03-03T10:00:00Z");

    assert!(matches!(
        swap.accept(&sub("bob"), now),
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(matches!(
        swap.refuse(&sub("carol"), now),
        Err(CoreError::PermissionDenied { .. })
    ));
    assert_eq!(swap.state, SwapState::Pending);

    swap.accept(&sub("alice"), now).unwrap();
    assert_eq!(swap.state, SwapState::Accepted);
    assert_eq!(swap.decided_at, Some(now));
    assert!(matches!(
        swap.refuse(&sub("alice"), now),
        Err(CoreError::ScheduleRefused { .. })
    ));
}

#[test]
fn a_swap_whose_shift_has_started_is_expired() {
    let mut swap = pending("bob", "alice");
    let started = utc("2027-03-08T09:00:00Z");

    assert_eq!(
        swap.state_at(utc("2027-03-08T08:59:59Z")),
        SwapState::Pending
    );
    assert_eq!(swap.state_at(started), SwapState::Expired);
    assert!(matches!(
        swap.accept(&sub("alice"), started),
        Err(CoreError::ScheduleRefused { .. })
    ));
    assert_eq!(swap.state, SwapState::Pending);
}

#[test]
fn a_swap_with_oneself_is_invalid() {
    assert!(
        Swap::request(
            SwapId(Uuid::new_v4()),
            Role::Primary,
            utc("2027-03-08T09:00:00Z"),
            sub("bob"),
            sub("bob"),
            utc("2027-03-02T10:00:00Z"),
        )
        .is_err()
    );
}

#[test]
fn accepting_a_swap_gives_the_target_the_whole_shift() {
    let rotation = trio();
    let swap = pending("bob", "alice");
    let made = swap_override(&swap, &rotation, &[], OverrideId(Uuid::new_v4())).unwrap();

    assert_eq!(made.role, Role::Primary);
    assert_eq!(made.subject, sub("alice"));
    assert_eq!(made.starts_at, utc("2027-03-08T09:00:00Z"));
    assert_eq!(made.ends_at, utc("2027-03-15T09:00:00Z"));
}

#[test]
fn a_swap_is_refused_once_the_requester_lost_the_role() {
    let rotation = trio();
    let swap = pending("bob", "alice");
    let taken = [replacement(
        Role::Primary,
        "alice",
        "2027-03-07T00:00:00Z",
        "2027-03-20T00:00:00Z",
    )];

    assert!(matches!(
        swap_override(&swap, &rotation, &taken, OverrideId(Uuid::new_v4())),
        Err(CoreError::ScheduleRefused { .. })
    ));
}

#[test]
fn a_swap_request_names_a_future_shift_the_requester_holds() {
    let rotation = trio();
    let roster = Roster::new(&rotation, &[]);
    let now = utc("2027-03-02T10:00:00Z");
    let ask = |role, at: &str, who: &str| {
        check_swap_request(&roster, &rotation, role, utc(at), &sub(who), now)
    };

    assert!(ask(Role::Primary, "2027-03-08T09:00:00Z", "bob").is_ok());
    assert!(ask(Role::Secondary, "2027-03-08T09:00:00Z", "carol").is_ok());
    assert!(matches!(
        ask(Role::Primary, "2027-03-08T09:00:00Z", "alice"),
        Err(CoreError::ScheduleRefused { .. })
    ));
    assert!(matches!(
        ask(Role::Primary, "2027-03-09T09:00:00Z", "bob"),
        Err(CoreError::InvalidSchedule { .. })
    ));
    assert!(matches!(
        ask(Role::Primary, "2027-03-01T09:00:00Z", "alice"),
        Err(CoreError::ScheduleRefused { .. })
    ));
}

#[test]
fn a_pending_swap_offers_accept_and_refuse_to_everybody() {
    let id = SwapId(Uuid::nil());
    let actions = swap_actions(id, SwapState::Pending).unwrap();
    let wire = serde_json::to_value(&actions).unwrap();

    assert_eq!(
        wire,
        json!([
            {
                "id": "oncall.swap_accept",
                "label": "Accepter",
                "style": "success",
                "method": "POST",
                "path": "/platform/oncall/swaps/00000000-0000-0000-0000-000000000000/accept"
            },
            {
                "id": "oncall.swap_refuse",
                "label": "Refuser",
                "style": "danger",
                "method": "POST",
                "path": "/platform/oncall/swaps/00000000-0000-0000-0000-000000000000/refuse"
            }
        ])
    );
    for state in [SwapState::Accepted, SwapState::Refused, SwapState::Expired] {
        assert!(swap_actions(id, state).unwrap().is_empty());
    }
}

#[test]
fn swap_states_round_trip_through_their_names() {
    for state in SwapState::ALL {
        assert_eq!(SwapState::from_str(state.as_str()).unwrap(), state);
    }
    for role in Role::ALL {
        assert_eq!(Role::from_str(role.as_str()).unwrap(), role);
    }
}
