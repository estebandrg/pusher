//! Posting hours suggested from `metrics.overview`: only what was measured, with its sample size.

use serde_json::Value;

const MIN_POSTS: u64 = 3;
const SHOWN: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Hour {
    pub hour: u8,
    pub views: u64,
    pub posts: u64,
}

impl Hour {
    pub(crate) fn label(&self) -> String {
        let plural = if self.posts == 1 { "post" } else { "posts" };
        format!("{:02}:00 · {} avg views · {} {plural}", self.hour, self.views, self.posts)
    }
}

/// The best local hours by mean views per post; none until enough posts are measured.
pub(crate) fn suggestions(overview: &Value) -> Vec<Hour> {
    let mut hours: Vec<Hour> = overview["hours"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| {
            let hour = u8::try_from(h["local_hour"].as_u64()?).ok().filter(|h| *h < 24)?;
            let posts = h["posts"].as_u64().filter(|p| *p > 0)?;
            Some(Hour { hour, views: h["views"].as_u64()? / posts, posts })
        })
        .collect();
    if hours.iter().map(|h| h.posts).sum::<u64>() < MIN_POSTS {
        return vec![];
    }
    hours.sort_by(|a, b| b.views.cmp(&a.views).then(a.hour.cmp(&b.hour)));
    hours.truncate(SHOWN);
    hours
}

/// The typed times with this hour added, unless one of them is already in it.
pub(crate) fn with_hour(typed: &str, hour: u8) -> Option<String> {
    let taken = typed.split([',', ' ']).any(|t| t.split_once(':').and_then(|(h, _)| h.parse::<u8>().ok()) == Some(hour));
    if taken {
        return None;
    }
    let before = typed.trim().trim_end_matches([',', ' ']);
    let comma = if before.is_empty() { "" } else { ", " };
    Some(format!("{before}{comma}{hour:02}:00"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn overview(hours: &[(u64, u64, u64)]) -> Value {
        json!({"hours": hours.iter().map(|(h, posts, views)| json!({"local_hour": h, "posts": posts, "views": views})).collect::<Vec<_>>()})
    }

    #[test]
    fn nothing_is_suggested_below_three_measured_posts_overall() {
        assert!(suggestions(&overview(&[])).is_empty());
        assert!(suggestions(&overview(&[(9, 1, 10), (18, 1, 20)])).is_empty());
        assert!(suggestions(&json!({})).is_empty());
        assert_eq!(suggestions(&overview(&[(9, 2, 10), (18, 1, 20)])).len(), 2);
        assert_eq!(suggestions(&overview(&[(9, 3, 10)])), [Hour { hour: 9, views: 3, posts: 3 }]);
    }

    #[test]
    fn the_best_three_hours_by_mean_views_carry_their_sample_size() {
        let got = suggestions(&overview(&[(7, 1, 5), (9, 2, 400), (12, 1, 50), (18, 1, 300), (20, 1, 50), (30, 4, 9999), (21, 0, 0)]));
        assert_eq!(got.iter().map(Hour::label).collect::<Vec<_>>(), [
            "18:00 · 300 avg views · 1 post", "09:00 · 200 avg views · 2 posts", "12:00 · 50 avg views · 1 post"]);
    }

    #[test]
    fn an_hour_is_added_once_to_what_was_typed() {
        assert_eq!(with_hour("", 9).as_deref(), Some("09:00"));
        assert_eq!(with_hour(" 18:00, ", 9).as_deref(), Some("18:00, 09:00"));
        assert_eq!(with_hour("18:00 21:30", 9).as_deref(), Some("18:00 21:30, 09:00"));
        assert_eq!(with_hour("09:30, 18:00", 9), None);
        assert_eq!(with_hour("9:00", 9), None);
    }
}
