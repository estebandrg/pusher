use super::*;
use serde_json::{Value, json};

fn ov(id: i64, account: &str, at: i64, state: &str, title: &str) -> OvSlot {
    OvSlot {
        metrics: Value::Null, id, account: account.into(), at, local_hour: None, title: title.into(),
        state: state.into(), reason: None, output: String::new(), output_exists: false, variant_id: None,
        variant_title: String::new(), template_name: String::new(), auto_publish: None, publish: None,
    }
}

#[test]
fn daemon_slots_become_plan_rows_in_the_owners_zone() {
    let tz = TimeZone::get("America/New_York").unwrap();
    // 2026-12-21T01:30:00Z is still the 20th at 20:30 in New York.
    let at = "2026-12-21T01:30:00Z".parse::<Timestamp>().unwrap().as_second();
    let slots = from_overview(&[
        ov(1, "@a", at, "planned", "Circle"),
        ov(2, "@b", at, "published", ""),
        ov(3, "@c", at, "failed", "Nope"),
        ov(4, "@d", at, "cancelled", "Gone"),
        ov(5, "@e", at, "missed", "Late"),
        ov(6, "@f", at, "ready", "Done"),
    ], &tz);
    assert_eq!(slots.iter().map(|s| s.channel.as_str()).collect::<Vec<_>>(), ["@a", "@b", "@f"]);
    assert_eq!((slots[0].date.as_str(), slots[0].time.as_str(), slots[0].state), ("2026-12-20", "20:30", "Planned"));
    assert_eq!(slots[1].title, "Post #2");
    assert_eq!(slots[1].confirmed_day.as_deref(), Some("2026-12-20"));
    let p = pulse(Some(&slots), "2026-12-20").unwrap();
    assert_eq!((p.uploaded_today, p.waiting), (1, 2));
}

#[test]
fn timeline_branches_by_channel_and_preserves_ties() {
    assert!(timeline(&[]).0.is_empty());
    let slots = [
        Slot::new("B", "later", "2026-05-02", "00:00"),
        Slot::new("A", "first", "2026-05-01", "08:00"),
        Slot::new("B", "same time", "2026-05-01", "08:00"),
        Slot::new("A", "second", "2026-05-01", "09:00"),
        Slot::new("C", "single", "2026-05-01", "13:00"),
    ];
    let (lanes, rows) = timeline(&slots);
    assert_eq!(lanes.iter().map(|l| (l.first, l.last)).collect::<Vec<_>>(), [(0, 2), (1, 4), (3, 3)]);
    assert_eq!(rows.iter().map(|r| (r.slot.title.as_str(), r.lane)).collect::<Vec<_>>(), [("first", 0), ("same time", 1), ("second", 0), ("single", 2), ("later", 1)]);
}

#[test]
fn pulse_counts_local_dates_and_orders_waiting_without_deduplicating_slots() {
    let slot = |date, time| Slot::new("A", "Edit", date, time);
    let mut slots = [slot("2026-12-31", "23:58"), slot("2027-01-01", "00:01"),
        slot("2026-12-31", "23:58"), slot("2027-01-01", "09:00"),
        slot("2027-01-01", "00:00"), slot("2027-01-01", "00:00")];
    slots[0].confirmed_day = Some("2026-12-31".into());
    slots[1].confirmed_day = Some("2027-01-01".into());
    slots[2].confirmed_day = Some("2027-01-01".into());
    assert_eq!(pulse(Some(&slots), "2026-12-31"), Some(Pulse { uploaded_today: 1, waiting: 3, next: Some(4) }));
    assert_eq!(pulse(Some(&slots), "2027-01-01"), Some(Pulse { uploaded_today: 2, waiting: 3, next: Some(4) }));
    assert_eq!(pulse(Some(&slots), "2027-01-02"), Some(Pulse { uploaded_today: 0, waiting: 3, next: Some(4) }));
    assert_eq!(pulse(Some(&[]), "2027-01-01"), Some(Pulse { uploaded_today: 0, waiting: 0, next: None }));
    assert_eq!(pulse(None, "2027-01-01"), None);
}

