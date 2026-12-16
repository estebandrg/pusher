use super::*;
use std::{fs, path::PathBuf};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("pusher-schedule-{}-{stamp}-{seq}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> PathBuf {
        self.0.join("channel-schedule.json")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn validates_local_date_wall_time_and_names() {
    let slot = Slot::new(" Travel ", "  Río cuts  ", "2000-02-29", "23:59").unwrap();
    assert_eq!((&*slot.channel, &*slot.title, &*slot.date, &*slot.time), ("Travel", "Río cuts", "2000-02-29", "23:59"));
    assert!(Slot::new("a", "b", "2024-01-01", "00:00").is_ok());
    for date in ["1900-02-29", "2025-02-29", "2025-04-31", "2025-01-00", "2025-00-01", "2025-13-01", "0000-01-01", "2025-4-01", "２０２５-01-01"] {
        assert_eq!(Slot::new("a", "b", date, "08:30"), Err("Enter a valid calendar date (YYYY-MM-DD)."));
    }
    for time in ["24:00", "08:60", "8:30", "08:30Z", "08:30:00"] {
        assert_eq!(Slot::new("a", "b", "2025-01-01", time), Err("Enter a local wall time (HH:MM, 00:00–23:59)."));
    }
    assert_eq!(Slot::new("  ", "b", "2025-01-01", "08:30"), Err("Enter a channel name (1–64 characters)."));
    assert_eq!(Slot::new("a", "line\nbreak", "2025-01-01", "08:30"), Err("Enter a slot title (1–120 characters)."));
    assert!(Slot::new(&"a".repeat(64), &"b".repeat(120), "2025-01-01", "08:30").is_ok());
    assert!(Slot::new(&"a".repeat(65), "b", "2025-01-01", "08:30").is_err());
    assert!(Slot::new("a", &"b".repeat(121), "2025-01-01", "08:30").is_err());
}

#[test]
fn timeline_branches_by_channel_and_preserves_ties() {
    assert!(timeline(&[]).0.is_empty());
    let slots = [
        Slot::new("B", "later", "2026-05-02", "00:00").unwrap(),
        Slot::new("A", "first", "2026-05-01", "08:00").unwrap(),
        Slot::new("B", "same time", "2026-05-01", "08:00").unwrap(),
        Slot::new("A", "second", "2026-05-01", "09:00").unwrap(),
        Slot::new("C", "single", "2026-05-01", "13:00").unwrap(),
    ];
    let (lanes, rows) = timeline(&slots);
    assert_eq!(lanes.iter().map(|l| (l.first, l.last)).collect::<Vec<_>>(), [(0, 2), (1, 4), (3, 3)]);
    assert_eq!(rows.iter().map(|r| (r.slot.title.as_str(), r.lane)).collect::<Vec<_>>(), [("first", 0), ("same time", 1), ("second", 0), ("single", 2), ("later", 1)]);
}

#[test]
fn pulse_counts_local_dates_and_orders_waiting_without_deduplicating_slots() {
    let slot = |date, time| Slot::new("A", "Edit", date, time).unwrap();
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

#[test]
fn creates_and_updates_only_matching_snapshot() {
    let fixture = Fixture::new();
    let path = fixture.path();
    let one = br#"{"version":1,"slots":[]}"#;
    let two = br#"{"version":1,"slots":[{"title":"Example"}]}"#;
    assert_eq!(read(&path).unwrap(), None);
    assert!(!path.exists());
    save(&path, None, one).unwrap();
    assert_eq!(read(&path).unwrap().as_deref(), Some(one.as_slice()));
    assert!(save(&path, None, two).is_err());
    assert_eq!(fs::read(&path).unwrap(), one);
    save(&path, Some(one), two).unwrap();
    assert_eq!(read(&path).unwrap().as_deref(), Some(two.as_slice()));
    assert!(save(&path, Some(one), one).is_err());
    assert_eq!(fs::read(&path).unwrap(), two);
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
}

#[test]
fn does_not_replace_external_invalid_file_or_unowned_staging_file() {
    let fixture = Fixture::new();
    let path = fixture.path();
    fs::write(&path, b"malformed").unwrap();
    assert!(save(&path, None, b"{}").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"malformed");
    let staging = fixture.0.join(".channel-schedule.json.pending");
    fs::write(&staging, b"in use").unwrap();
    let error = save(&path, Some(b"malformed"), b"{}").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(error.to_string(), format!("A save is pending or was interrupted at {}. Close all Pusher instances, move that pending file aside as a backup, then reopen Pusher.", staging.display()));
    assert_eq!(fs::read(&path).unwrap(), b"malformed");
    assert_eq!(fs::read(&staging).unwrap(), b"in use");
    let backup = fixture.0.join("pending.backup");
    fs::rename(&staging, &backup).unwrap();
    save(&path, Some(b"malformed"), b"{}").unwrap();
    assert_eq!(fs::read(&backup).unwrap(), b"in use");
    assert_eq!(fs::read(&path).unwrap(), b"{}");
    assert!(!staging.exists());
}
