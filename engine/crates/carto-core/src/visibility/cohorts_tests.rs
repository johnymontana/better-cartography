use super::cohorts::*;
use crate::LayerId;
use crate::lookout_evidence::LookoutRecord;
use serde_json::json;
fn day(year: u16, month: u8, day: u8) -> CalendarDay {
    CalendarDay { year, month, day }
}
fn record(episodes: serde_json::Value) -> LookoutRecord {
    serde_json::from_value(json!({"site_id":"0007","citations":{"log":{"citation":"QA source","confidence":"documented"}},
        "structures":{"cab":{"status":"standing","citation_id":"log"}},"episodes":episodes,"heights":{}})).unwrap()
}
fn declared(question: CohortQuestion) -> CohortDefinition {
    CohortDefinition {
        source_fork: LayerId::new(),
        purpose: "QA control".into(),
        question,
        unknown: UnknownMembership::KeepUncertain,
        selected_features: None,
    }
}
#[test]
fn period_union_and_as_of_date_distinguish_observation_from_continuity() {
    use Membership::*;
    let observation = json!({"structure_id":"cab","status":"staffed","observed_on":{"year":1966,"qualifier":"reported"},"continuous":false,"citation_id":"log"});
    let a = record(json!({"season":observation}));
    let period = declared(CohortQuestion::OperatingDuring {
        start: day(1966, 1, 1),
        end: day(1966, 12, 31),
    });
    let date = declared(CohortQuestion::OperatingOn {
        date: day(1966, 7, 1),
    });
    assert_eq!(
        period.decide("local", Some(&a), false).unwrap().membership,
        Included
    );
    assert_eq!(
        date.decide("local", Some(&a), false).unwrap().membership,
        Uncertain
    );
    let mut b = record(
        json!({"service":{"structure_id":"cab","status":"staffed","first_operated":{"year":1965,"qualifier":"reported"},
        "last_operated":{"year":1967,"qualifier":"reported"},"continuous":false,"citation_id":"log"}}),
    );
    assert_eq!(
        date.decide("local", Some(&b), false).unwrap().membership,
        Uncertain
    );
    b.episodes.get_mut("service").unwrap().continuous = true;
    assert_eq!(
        date.decide("local", Some(&b), false).unwrap().membership,
        Included
    );
}
#[test]
fn conflicting_same_day_observations_and_duplicate_candidates_remain_reviewable() {
    use Membership::*;
    let observation = |status: &str| json!({"structure_id":"cab","status":status,"observed_on":{"year":2024,"month":8,"day":9,"qualifier":"reported"},"continuous":false,"citation_id":"log"});
    let mut a =
        record(json!({"morning":observation("staffed"),"evening":observation("unstaffed")}));
    let mut date = declared(CohortQuestion::OperatingOn {
        date: day(2024, 8, 9),
    });
    let answer = date.decide("local", Some(&a), false).unwrap();
    assert_eq!(
        (answer.membership, answer.episode_ids.len()),
        (Uncertain, 2)
    );
    a.episodes.remove("morning");
    assert_eq!(
        date.decide("local", Some(&a), false).unwrap().membership,
        Excluded
    );
    let standing = declared(CohortQuestion::StandingInObservation);
    assert_eq!(
        standing
            .decide("local", Some(&a), false)
            .unwrap()
            .membership,
        Included
    );
    a.duplicate_candidate_of = Some("0008".into());
    assert_eq!(
        standing
            .decide("local", Some(&a), false)
            .unwrap()
            .membership,
        Uncertain
    );
    assert_eq!(
        standing.decide("local", None, false).unwrap().membership,
        Uncertain
    );
    date.selected_features = Some(Default::default());
    assert_eq!(
        date.decide("local", None, false).unwrap().membership,
        Excluded
    );
    assert!(
        declared(CohortQuestion::OperatingOn {
            date: day(1900, 2, 29)
        })
        .validate()
        .is_err()
    );
    assert!(
        declared(CohortQuestion::OperatingOn {
            date: day(2000, 2, 29)
        })
        .validate()
        .is_ok()
    );
}

#[test]
fn replacement_structure_and_independent_days_in_a_season_are_separate_evidence() {
    use Membership::*;
    let episode = |status: &str, cab: &str, day: u8| {
        json!({"structure_id":cab,"status":status,
        "observed_on":{"year":2024,"month":8,"day":day,"qualifier":"reported"},"continuous":false,"citation_id":"log"})
    };
    let mut r = record(json!({"old":episode("closed","cab",9)}));
    r.structures
        .insert("replacement".into(), r.structures["cab"].clone());
    let date = declared(CohortQuestion::OperatingOn {
        date: day(2024, 8, 9),
    });
    assert_eq!(
        date.decide("local", Some(&r), false).unwrap().membership,
        Uncertain
    );
    r.episodes.insert(
        "new".into(),
        serde_json::from_value(episode("staffed", "replacement", 9)).unwrap(),
    );
    assert_eq!(
        date.decide("local", Some(&r), false).unwrap().membership,
        Included
    );
    let season = declared(CohortQuestion::OperatingDuring {
        start: day(2024, 6, 1),
        end: day(2024, 9, 30),
    });
    r.episodes.get_mut("old").unwrap().structure_id = None;
    assert_eq!(
        season.decide("local", Some(&r), false).unwrap().membership,
        Uncertain
    );
    r.episodes.insert(
        "new-shift".into(),
        serde_json::from_value(episode("staffed", "replacement", 10)).unwrap(),
    );
    let decision = season.decide("local", Some(&r), false).unwrap();
    assert_eq!(decision.membership, Included);
    assert_eq!(
        decision.episode_ids.into_iter().collect::<Vec<_>>(),
        ["new-shift"]
    );
}

#[test]
fn consecutive_closures_across_leap_day_jointly_cover_a_staffing_witness() {
    let span = |status: &str, m: u8, d: u8, last_m: u8, last_d: u8| {
        json!({"status":status,"continuous":true,"citation_id":"log",
        "first_operated":{"year":2024,"month":m,"day":d,"qualifier":"reported"},
        "last_operated":{"year":2024,"month":last_m,"day":last_d,"qualifier":"reported"}})
    };
    let q = declared(CohortQuestion::OperatingDuring {
        start: day(2024, 2, 26),
        end: day(2024, 3, 4),
    });
    let mut r = record(
        json!({"on":span("staffed",2,26,3,4),"feb":span("closed",2,26,2,29),"mar":span("unstaffed",3,1,3,4)}),
    );
    let result = q.decide("local", Some(&r), false).unwrap();
    assert_eq!(result.membership, Membership::Uncertain);
    assert_eq!(result.episode_ids.len(), 3);
    let on = r.episodes.remove("on").unwrap();
    assert_eq!(
        q.decide("local", Some(&r), false).unwrap().membership,
        Membership::Excluded
    );
    r.episodes
        .get_mut("feb")
        .unwrap()
        .last_operated
        .as_mut()
        .unwrap()
        .day = Some(28);
    assert_eq!(
        q.decide("local", Some(&r), false).unwrap().membership,
        Membership::Uncertain
    );
    r.episodes.insert("on".into(), on);
    assert_eq!(
        q.decide("local", Some(&r), false).unwrap().membership,
        Membership::Included
    );
}
