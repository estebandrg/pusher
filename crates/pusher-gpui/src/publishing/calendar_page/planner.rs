//! Dates are civil days in the workspace window's zone, not 24-hour intervals.
use crate::{
    flow_model::AccountView,
    overview_model::{self as om, OvSlot},
};
use jiff::{Span, civil::Date, tz::TimeZone};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Period {
    Day,
    Week,
    Month,
}

pub(super) fn week_start(date: Date, sunday: bool) -> Date {
    if !sunday {
        return om::monday_of(date);
    }
    let offset = (i64::from(date.weekday().to_monday_zero_offset()) + 1) % 7;
    date.checked_sub(Span::new().days(offset)).unwrap_or(date)
}

impl Period {
    pub fn shift(self, focus: Date, direction: i64) -> Date {
        let step = match self {
            Self::Day => Span::new().days(direction),
            Self::Week => Span::new().days(7 * direction),
            Self::Month => Span::new().months(direction),
        };
        focus.checked_add(step).unwrap_or(focus)
    }
    fn days(self, focus: Date, sunday: bool) -> Vec<Date> {
        match self {
            Self::Day => vec![focus],
            Self::Week => om::week_days(week_start(focus, sunday)),
            Self::Month => (0..focus.last_of_month().day())
                .filter_map(|i| focus.first_of_month().checked_add(Span::new().days(i64::from(i))).ok())
                .collect(),
        }
    }
    pub fn label(self, focus: Date, sunday: bool) -> String {
        match self {
            Self::Day => focus.strftime("%A, %d %B %Y").to_string(),
            Self::Week => om::week_range_label(week_start(focus, sunday)),
            Self::Month => focus.strftime("%B %Y").to_string(),
        }
    }
}

pub(super) struct Planner {
    pub focus: Option<Date>,
    pub period: Period,
    pub network: &'static str,
    pub account: Option<String>,
    pub cancelled: bool,
    pub adding: bool,
}

impl Default for Planner {
    fn default() -> Self {
        Self {
            focus: None,
            period: Period::Day,
            network: "All",
            account: None,
            cancelled: false,
            adding: false,
        }
    }
}

// Slots identify an account by handle. Do not attribute ambiguous names to a network.
pub(super) fn platform<'a>(accounts: &'a [AccountView], handle: &str) -> &'a str {
    let mut names = accounts
        .iter()
        .filter(|a| a.handle.eq_ignore_ascii_case(handle))
        .map(|a| a.platform().0);
    let first = names.next().unwrap_or("Unknown");
    if names.all(|name| name == first) {
        first
    } else {
        "Unknown"
    }
}

pub(super) fn upload_start(focus: Date, next_hour: Date) -> Date {
    focus.max(next_hour)
}

pub(super) type Days<'a> = BTreeMap<Date, Vec<&'a OvSlot>>;
impl Planner {
    pub fn buckets<'a>(
        &self,
        focus: Date,
        zone: &TimeZone,
        slots: &'a [OvSlot],
        accounts: &[AccountView],
        sunday: bool,
    ) -> Days<'a> {
        let mut days: Days = self
            .period
            .days(focus, sunday)
            .into_iter()
            .map(|d| (d, vec![]))
            .collect();
        for slot in slots {
            if !om::is_visible(slot, self.cancelled, self.account.as_deref()) {
                continue;
            }
            let Some(rows) = om::local_date(slot.at, zone).and_then(|d| days.get_mut(&d)) else {
                continue;
            };
            if self.network == "All" || platform(accounts, &slot.account) == self.network {
                rows.push(slot);
            }
        }
        days
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow_model::parse_accounts;
    use jiff::civil::date;
    use serde_json::json;
    #[test]
    fn focused_day_week_and_month_cross_year_and_leap_days() {
        let last = date(2024, 12, 31);
        assert_eq!(Period::Day.shift(last, 1), date(2025, 1, 1));
        assert_eq!(Period::Week.days(last, false), om::week_days(date(2024, 12, 30)));
        assert_eq!(Period::Month.shift(date(2024, 1, 31), 1), date(2024, 2, 29));
        assert_eq!(Period::Month.days(date(2024, 2, 6), false).len(), 29);
        assert_eq!(Period::Day.days(last, false), vec![last]);
    }
    #[test]
    fn platform_filter_does_not_guess_unknown_or_shared_handles() {
        let accounts = parse_accounts(&json!({"accounts":[
            {"id":1,"handle":"@a","network":"youtube"},
            {"id":2,"handle":"@b","network":"instagram"},
            {"id":3,"handle":"@b","network":"tiktok"}
        ]}));
        assert_eq!(platform(&accounts, "@A"), "YouTube");
        assert_eq!(platform(&accounts, "@b"), "Unknown");
        assert_eq!(platform(&accounts, "@removed"), "Unknown");
    }
    #[test]
    fn filters_compose_and_preserve_local_midnight() {
        let zone = TimeZone::get("America/Argentina/Buenos_Aires").unwrap();
        let slots = om::parse_overview(&json!({"slots":[
            {"id":1,"at":0,"account":"@a"}, {"id":2,"at":0,"account":"@b"},
            {"id":3,"at":0,"account":"@a","state":"cancelled"}
        ]}));
        let accounts = parse_accounts(&json!({"accounts":[{"id":1,"handle":"@a","network":"youtube"}]}));
        let mut plan = Planner::default();
        plan.network = "YouTube";
        let day = date(1969, 12, 31);
        let rows = plan.buckets(day, &zone, &slots, &accounts, false);
        assert_eq!(rows[&day].len(), 1);
        assert_eq!(rows[&day][0].id, 1);
        plan.cancelled = true;
        assert_eq!(plan.buckets(day, &zone, &slots, &accounts, false)[&day].len(), 2);
        plan.account = Some("@b".into());
        assert!(plan.buckets(day, &zone, &slots, &accounts, false)[&day].is_empty());
    }
    #[test]
    fn add_upload_preserves_the_selected_day_and_never_defaults_to_the_past() {
        let next = date(2027, 1, 1);
        assert_eq!(upload_start(date(2026, 12, 31), next), next);
        assert_eq!(upload_start(date(2027, 2, 8), next), date(2027, 2, 8));
    }
}

#[test]
fn week_and_grid_share_sunday_boundaries() {
    let sunday = Date::constant(2027, 1, 3);
    assert_eq!(week_start(sunday, true), sunday);
    assert_eq!(week_start(sunday, false), Date::constant(2026, 12, 28));
    assert_eq!(
        week_start(Date::constant(2027, 1, 1), true),
        Date::constant(2026, 12, 27)
    );
}
