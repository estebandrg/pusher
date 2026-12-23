use crate::overview_model::{self as om, Kind, OvSlot};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) struct Slot {
    pub channel: String,
    pub title: String,
    pub date: String,
    pub time: String,
    pub confirmed_day: Option<String>,
    /// The daemon's label for the slot ("Planned", "Ready", "Published").
    pub state: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pulse {
    pub uploaded_today: usize,
    pub waiting: usize,
    pub next: Option<usize>,
}

pub(crate) fn pulse(slots: Option<&[Slot]>, today: &str) -> Option<Pulse> {
    let slots = slots?;
    let mut summary = Pulse { uploaded_today: 0, waiting: 0, next: None };
    for (index, slot) in slots.iter().enumerate() {
        if let Some(day) = &slot.confirmed_day {
            summary.uploaded_today += usize::from(day == today);
        } else {
            summary.waiting += 1;
            if summary.next.is_none_or(|next: usize| slot.schedule_key() < slots[next].schedule_key()) {
                summary.next = Some(index);
            }
        }
    }
    Some(summary)
}

impl Slot {
    fn schedule_key(&self) -> (&str, &str) {
        (&self.date, &self.time)
    }

    pub(crate) fn new(channel: &str, title: &str, date: &str, time: &str) -> Self {
        Self { channel: channel.into(), title: title.into(), date: date.into(), time: time.into(), confirmed_day: None, state: "" }
    }
}

/// The daemon's slots as the plan shows them, in the owner's time zone: slots
/// still to go out (planned, creating, ready) wait; published ones count as
/// uploaded on their day. Failed, missed and cancelled slots belong to Calendar.
pub(crate) fn from_overview(slots: &[OvSlot], tz: &TimeZone) -> Vec<Slot> {
    slots.iter().filter_map(|s| {
        let kind = om::kind(&s.state);
        if !matches!(kind, Kind::Planned | Kind::Creating | Kind::Ready | Kind::Published) {
            return None;
        }
        let local = Timestamp::from_second(s.at).ok()?.to_zoned(tz.clone());
        let date = local.date().to_string();
        let mut slot = Slot::new(&s.account, &om::display_title(s), &date, &local.strftime("%H:%M").to_string());
        slot.state = om::state_label(&s.state).0;
        if kind == Kind::Published {
            slot.confirmed_day = Some(date);
        }
        Some(slot)
    }).collect()
}

pub(crate) struct Row<'a> {
    pub index: usize,
    pub slot: &'a Slot,
    pub lane: usize,
}

pub(crate) struct Lane {
    pub first: usize,
    pub last: usize,
}

pub(crate) fn timeline(slots: &[Slot]) -> (Vec<Lane>, Vec<Row<'_>>) {
    let mut chronological: Vec<_> = slots.iter().enumerate().collect();
    chronological.sort_by_key(|(_, slot)| slot.schedule_key());
    let mut channels = HashMap::new();
    let mut lanes = Vec::new();
    let rows = chronological.into_iter().enumerate().map(|(row, (index, slot))| {
        let lane = *channels.entry(slot.channel.as_str()).or_insert_with(|| {
            lanes.push(Lane { first: row, last: row });
            lanes.len() - 1
        });
        lanes[lane].last = row;
        Row { index, slot, lane }
    }).collect();
    (lanes, rows)
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
