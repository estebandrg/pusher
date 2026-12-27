//! The create / edit campaign form: what is typed, what is sent, and which replies still count.

use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const PRIVACY: [&str; 4] = ["PUBLIC_TO_EVERYONE", "MUTUAL_FOLLOW_FRIENDS", "FOLLOWER_OF_CREATOR", "SELF_ONLY"];
pub(crate) const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const CHOOSE_PRIVACY: &str = "Choose who can see the posts.";
const NOTHING: &str = "Nothing has changed.";

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Field {
    Name,
    Times,
    EveryDays,
    StartsOn,
    EndsOn,
    TimeZone,
}

/// The owner's choice about automatic publishing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Auto {
    /// Editing: the stored consent is left as it is.
    Keep,
    Off,
    On(Option<&'static str>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Step {
    Preview,
    Save,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Preview {
    /// ("2027-01-02 18:00 · @a", "Title" or "Skipped: why").
    pub rows: Vec<(String, String)>,
    pub total: u64,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Ignored,
    Previewed,
    Saved,
    Failed,
}

pub(crate) struct Form {
    stamp: u64,
    /// The `campaign.get` answer being edited.
    original: Option<Value>,
    text: [String; 6],
    pub template_id: Option<i64>,
    pub accounts: Vec<i64>,
    pub rotate: bool,
    pub weekly: bool,
    pub weekdays: Vec<&'static str>,
    pub auto: Auto,
    pub auto_generate: bool,
    pub auto_approve: bool,
    pub busy: Option<Step>,
    pub preview: Option<Preview>,
    pub error: Option<String>,
}

impl Form {
    pub(crate) fn new(zone: &str) -> Self {
        let mut text: [String; 6] = Default::default();
        text[Field::EveryDays as usize] = "1".into();
        text[Field::TimeZone as usize] = zone.into();
        Self {
            stamp: ticket(),
            original: None,
            text,
            template_id: None,
            accounts: vec![],
            rotate: false,
            weekly: false,
            weekdays: vec![],
            auto: Auto::Off,
            auto_generate: false,
            auto_approve: false,
            busy: None,
            preview: None,
            error: None,
        }
    }

    pub(crate) fn edit(campaign: &Value) -> Option<Self> {
        campaign["id"].as_i64()?;
        let string = |k: &str| campaign[k].as_str().unwrap_or_default().to_owned();
        let times: Vec<&str> = campaign["times"].as_array()?.iter().filter_map(Value::as_str).collect();
        let mut form = Self::new(&string("time_zone"));
        form.set_text(Field::Name, campaign["name"].as_str()?);
        form.set_text(Field::Times, &times.join(", "));
        form.set_text(Field::StartsOn, &string("starts_on"));
        form.set_text(Field::EndsOn, &string("ends_on"));
        form.template_id = campaign["template_id"].as_i64();
        form.accounts = campaign["accounts"].as_array()?.iter().filter_map(Value::as_i64).collect();
        form.rotate = campaign["time_mode"] == "rotate";
        if let Some(n) = campaign["every_days"].as_i64() {
            form.set_text(Field::EveryDays, &n.to_string());
        }
        if let Some(days) = campaign["weekdays"].as_array() {
            form.weekly = true;
            form.weekdays = WEEKDAYS.into_iter().filter(|d| days.iter().any(|x| x == d)).collect();
        }
        if !campaign["auto_publish"].is_null() {
            form.auto = Auto::Keep;
        }
        form.auto_generate = campaign["auto_generate"] == true;
        form.auto_approve = campaign["auto_approve"] == true;
        form.original = Some(campaign.clone());
        Some(form)
    }

    pub(crate) fn editing(&self) -> Option<i64> {
        self.original.as_ref()?["id"].as_i64()
    }

    pub(crate) fn original(&self) -> Option<&Value> {
        self.original.as_ref()
    }

    pub(crate) fn text(&self, field: Field) -> &str {
        &self.text[field as usize]
    }

    /// Whether the form may change now; a change makes any pending answer and preview stale.
    fn touch(&mut self) -> bool {
        if self.busy == Some(Step::Save) {
            return false;
        }
        self.stamp = ticket();
        (self.busy, self.preview, self.error) = (None, None, None);
        true
    }

    pub(crate) fn set_text(&mut self, field: Field, value: &str) {
        if self.text(field) != value && self.touch() {
            self.text[field as usize] = value.into();
        }
    }

    pub(crate) fn set_template(&mut self, id: i64) {
        if self.template_id != Some(id) && self.touch() {
            self.template_id = Some(id);
        }
    }

    pub(crate) fn toggle_account(&mut self, id: i64) {
        if self.touch() {
            match self.accounts.iter().position(|a| *a == id) {
                Some(i) => drop(self.accounts.remove(i)),
                None => self.accounts.push(id),
            }
        }
    }

    pub(crate) fn set_rotate(&mut self, on: bool) {
        if self.rotate != on && self.touch() {
            self.rotate = on;
        }
    }

    pub(crate) fn set_weekly(&mut self, on: bool) {
        if self.weekly != on && self.touch() {
            self.weekly = on;
        }
    }

    pub(crate) fn toggle_weekday(&mut self, day: &'static str) {
        if self.touch() {
            let had = self.weekdays.contains(&day);
            self.weekdays = WEEKDAYS.into_iter().filter(|d| if *d == day { !had } else { self.weekdays.contains(d) }).collect();
        }
    }

    pub(crate) fn set_auto(&mut self, auto: Auto) {
        if self.auto != auto && self.touch() {
            self.auto = auto;
        }
    }

    pub(crate) fn set_auto_generate(&mut self, on: bool) {
        if self.auto_generate != on && self.touch() {
            self.auto_generate = on;
        }
    }

    pub(crate) fn set_auto_approve(&mut self, on: bool) {
        if self.auto_approve != on && self.touch() {
            self.auto_approve = on;
        }
    }

    /// Everything the form says, except the consent.
    fn fields(&self) -> Map<String, Value> {
        let typed = |f: Field| self.text(f).trim();
        let mut body = Map::new();
        body.insert("name".into(), typed(Field::Name).into());
        if let Some(id) = self.template_id {
            body.insert("template_id".into(), id.into());
        }
        body.insert("accounts".into(), json!(self.accounts));
        let times: Vec<&str> = typed(Field::Times).split([',', ' ']).filter(|t| !t.is_empty()).collect();
        body.insert("times".into(), json!(times));
        body.insert("time_mode".into(), if self.rotate { "rotate" } else { "each" }.into());
        if self.weekly {
            body.insert("weekdays".into(), json!(self.weekdays));
        } else {
            let n = typed(Field::EveryDays);
            body.insert("every_days".into(), n.parse::<i64>().map_or_else(|_| n.into(), Value::from));
        }
        for (key, field) in [("time_zone", Field::TimeZone), ("starts_on", Field::StartsOn), ("ends_on", Field::EndsOn)] {
            if !typed(field).is_empty() {
                body.insert(key.into(), typed(field).into());
            }
        }
        body
    }

    /// The consent to send: `None` leaves what is stored alone.
    fn consent(&self) -> Result<Option<Value>, String> {
        let stored = self.original.as_ref().map_or(&Value::Null, |c| &c["auto_publish"]);
        Ok(match self.auto {
            Auto::Keep => None,
            Auto::Off => (!stored.is_null()).then_some(Value::Null),
            Auto::On(level) => {
                let level = level.ok_or(CHOOSE_PRIVACY)?;
                let mut consent = stored.as_object().cloned().unwrap_or_default();
                // A privacy level is a direct post: a stored draft mode does not survive it.
                consent.remove("mode");
                consent.insert("privacy_level".into(), level.into());
                let consent = Value::Object(consent);
                (consent != *stored).then_some(consent)
            }
        })
    }

    pub(crate) fn request(&self, step: Step) -> Result<(&'static str, Value), String> {
        let mut body = self.fields();
        let consent = self.consent()?;
        let Some(original) = &self.original else {
            body.extend(consent.map(|c| ("auto_publish".to_owned(), c)));
            for (key, on) in [("auto_generate", self.auto_generate), ("auto_approve", self.auto_approve)] {
                if on {
                    body.insert(key.into(), true.into());
                }
            }
            let command = if step == Step::Preview { "campaign.preview" } else { "campaign.create" };
            return Ok((command, Value::Object(body)));
        };
        if step == Step::Preview {
            body.extend(consent.filter(|c| !c.is_null()).map(|c| ("auto_publish".to_owned(), c)));
            body.insert("horizon_days".into(), original["horizon_days"].clone());
            body.insert("auto_generate".into(), self.auto_generate.into());
            body.insert("auto_approve".into(), self.auto_approve.into());
            return Ok(("campaign.preview", Value::Object(body)));
        }
        let before = Self::edit(original).map(|f| f.fields()).unwrap_or_default();
        let mut changed = Map::new();
        for key in ["name", "accounts", "times", "time_mode", "every_days", "weekdays", "ends_on"] {
            let now = body.get(key);
            // A missing cadence key is the other cadence, not a change.
            let cleared = now.is_none() && key == "ends_on";
            if (now.is_some() || cleared) && unordered(now) != unordered(before.get(key)) {
                changed.insert(key.into(), now.cloned().unwrap_or(Value::Null));
            }
        }
        changed.extend(consent.map(|c| ("auto_publish".to_owned(), c)));
        for (key, on) in [("auto_generate", self.auto_generate), ("auto_approve", self.auto_approve)] {
            if on != (original[key] == true) {
                changed.insert(key.into(), on.into());
            }
        }
        if changed.is_empty() {
            return Err(NOTHING.into());
        }
        changed.insert("id".into(), original["id"].clone());
        Ok(("campaign.update", Value::Object(changed)))
    }

    /// The command to run now and the stamp its answer must still match. Saving needs a preview.
    pub(crate) fn begin(&mut self, step: Step) -> Option<(&'static str, Value, u64)> {
        if self.busy.is_some() || (step == Step::Save && self.preview.is_none()) {
            return None;
        }
        match self.request(step) {
            Ok((command, body)) => {
                (self.busy, self.error) = (Some(step), None);
                Some((command, body, self.stamp))
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    pub(crate) fn answered(&mut self, stamp: u64, step: Step, reply: Result<Value, String>) -> Outcome {
        if stamp != self.stamp || self.busy != Some(step) {
            return Outcome::Ignored;
        }
        self.busy = None;
        match reply {
            Err(e) => {
                self.error = Some(e);
                Outcome::Failed
            }
            Ok(v) if step == Step::Preview => {
                self.preview = Some(preview(&v));
                Outcome::Previewed
            }
            Ok(_) => Outcome::Saved,
        }
    }
}

fn ticket() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Lists compare by content: the order accounts or times were chosen in changes nothing.
fn unordered(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Array(list)) => {
            let mut list = list.clone();
            list.sort_by_key(Value::to_string);
            Value::Array(list)
        }
        Some(v) => v.clone(),
        None => Value::Null,
    }
}

fn preview(reply: &Value) -> Preview {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let rows: Vec<(String, String)> = reply["occurrences"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let account = r["account"].as_str().map_or_else(|| format!("Account #{}", r["account_id"]), str::to_owned);
            let what = if r["verdict"] == "ok" { text(&r["variant_title"]) } else { format!("Skipped: {}", text(&r["reason"])) };
            (format!("{} {} · {account}", text(&r["local_date"]), text(&r["local_time"])), what)
        })
        .collect();
    let total = reply["total"].as_u64().unwrap_or(rows.len() as u64);
    Preview { rows, total }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled() -> Form {
        let mut f = Form::new("Europe/Madrid");
        f.set_text(Field::Name, "  Night  ");
        f.set_template(3);
        f.toggle_account(1);
        f.set_text(Field::Times, "21:00, 18:00");
        f
    }

    fn stored(auto: Value) -> Value {
        json!({"id": 9, "name": "Night", "template_id": 3, "accounts": [1, 2], "times": ["18:00", "21:00"], "time_mode": "each",
            "every_days": 2, "weekdays": null, "time_zone": "UTC", "starts_on": "2027-01-01", "ends_on": "2027-02-01", "horizon_days": 7,
            "auto_publish": auto, "auto_generate": true, "auto_approve": false})
    }

    fn consent() -> Value {
        json!({"privacy_level": "SELF_ONLY", "caption": "hi", "disable_comment": true, "disable_duet": false, "disable_stitch": false, "ai_label": true})
    }

    fn send(f: &Form) -> Value {
        f.request(Step::Save).unwrap().1
    }

    #[test]
    fn a_new_campaign_sends_its_fields_and_no_consent() {
        let f = filled();
        assert_eq!(f.auto, Auto::Off);
        let body = json!({"name": "Night", "template_id": 3, "accounts": [1], "times": ["21:00", "18:00"], "time_mode": "each", "every_days": 1, "time_zone": "Europe/Madrid"});
        assert_eq!(f.request(Step::Save).unwrap(), ("campaign.create", body.clone()));
        assert_eq!(f.request(Step::Preview).unwrap(), ("campaign.preview", body));
    }

    #[test]
    fn weekdays_rotation_and_dates_are_sent_as_chosen() {
        let mut f = filled();
        f.set_weekly(true);
        f.toggle_weekday("fri");
        f.toggle_weekday("mon");
        f.set_rotate(true);
        f.set_text(Field::StartsOn, " 2027-01-02 ");
        f.set_text(Field::EndsOn, "2027-02-01");
        let body = send(&f);
        assert_eq!((&body["weekdays"], &body["time_mode"], &body["starts_on"], &body["ends_on"]), (&json!(["mon", "fri"]), &json!("rotate"), &json!("2027-01-02"), &json!("2027-02-01")));
        assert!(body.get("every_days").is_none());
    }

    #[test]
    fn what_cannot_be_read_is_left_for_the_daemon_to_refuse() {
        let mut f = Form::new("UTC");
        f.set_text(Field::EveryDays, "x");
        let body = send(&f);
        assert_eq!(body["every_days"], "x");
        assert!(body.get("template_id").is_none());
    }

    #[test]
    fn publishing_automatically_needs_a_privacy_level() {
        let mut f = filled();
        f.set_auto(Auto::On(None));
        assert_eq!(f.request(Step::Save), Err("Choose who can see the posts.".into()));
        assert_eq!(f.begin(Step::Preview), None);
        assert_eq!(f.error.as_deref(), Some("Choose who can see the posts."));
        f.set_auto(Auto::On(Some("SELF_ONLY")));
        assert_eq!(send(&f)["auto_publish"], json!({"privacy_level": "SELF_ONLY"}));
    }

    #[test]
    fn an_untouched_edit_sends_nothing_and_keeps_the_consent() {
        let f = Form::edit(&stored(consent())).unwrap();
        assert_eq!((f.editing(), &f.auto), (Some(9), &Auto::Keep));
        assert_eq!(f.request(Step::Save), Err("Nothing has changed.".into()));
        assert_eq!(Form::edit(&stored(Value::Null)).unwrap().auto, Auto::Off);
        assert!(Form::edit(&json!({})).is_none());
    }

    #[test]
    fn an_edit_sends_only_what_changed() {
        let mut f = Form::edit(&stored(consent())).unwrap();
        f.set_text(Field::Name, "Late");
        assert_eq!(f.request(Step::Save).unwrap(), ("campaign.update", json!({"id": 9, "name": "Late"})));
        f.set_text(Field::Name, "Night");
        f.toggle_account(2);
        f.toggle_account(2);
        f.set_text(Field::Times, "21:00 18:00");
        f.set_text(Field::EndsOn, "");
        assert_eq!(send(&f), json!({"id": 9, "ends_on": null}));
        f.set_text(Field::EndsOn, "2027-02-01");
        f.toggle_account(2);
        f.set_rotate(true);
        f.set_text(Field::Times, "18:00, 22:00");
        f.set_text(Field::EveryDays, "3");
        assert_eq!(send(&f), json!({"id": 9, "accounts": [1], "time_mode": "rotate", "times": ["18:00", "22:00"], "every_days": 3}));
    }

    #[test]
    fn an_edit_switches_the_cadence_both_ways() {
        let mut f = Form::edit(&stored(Value::Null)).unwrap();
        f.set_weekly(true);
        f.toggle_weekday("tue");
        assert_eq!(send(&f), json!({"id": 9, "weekdays": ["tue"]}));
        let mut weekly = stored(Value::Null);
        weekly["every_days"] = Value::Null;
        weekly["weekdays"] = json!(["mon"]);
        let mut f = Form::edit(&weekly).unwrap();
        assert!(f.weekly);
        assert_eq!(f.request(Step::Save), Err("Nothing has changed.".into()));
        f.set_weekly(false);
        assert_eq!(send(&f), json!({"id": 9, "every_days": 1}));
    }

    #[test]
    fn an_edit_changes_the_consent_only_when_the_owner_chooses() {
        let mut f = Form::edit(&stored(consent())).unwrap();
        f.set_auto(Auto::Off);
        assert_eq!(send(&f), json!({"id": 9, "auto_publish": null}));
        f.set_auto(Auto::On(Some("PUBLIC_TO_EVERYONE")));
        let mut changed = consent();
        changed["privacy_level"] = json!("PUBLIC_TO_EVERYONE");
        assert_eq!(send(&f), json!({"id": 9, "auto_publish": changed}));
        f.set_auto(Auto::On(Some("SELF_ONLY")));
        assert_eq!(f.request(Step::Save), Err("Nothing has changed.".into()));
        let mut draft = consent();
        draft["mode"] = json!("draft");
        let mut f = Form::edit(&stored(draft)).unwrap();
        f.set_auto(Auto::On(Some("SELF_ONLY")));
        assert_eq!(send(&f), json!({"id": 9, "auto_publish": consent()}));
        let mut f = Form::edit(&stored(Value::Null)).unwrap();
        f.set_auto(Auto::Off);
        assert_eq!(f.request(Step::Save), Err("Nothing has changed.".into()));
    }

    #[test]
    fn an_edit_previews_the_whole_edited_campaign_without_rewriting_consent() {
        let mut f = Form::edit(&stored(consent())).unwrap();
        f.set_text(Field::Name, "Late");
        assert_eq!(f.request(Step::Preview).unwrap(), ("campaign.preview", json!({"name": "Late", "template_id": 3, "accounts": [1, 2],
            "times": ["18:00", "21:00"], "time_mode": "each", "every_days": 2, "time_zone": "UTC", "starts_on": "2027-01-01", "ends_on": "2027-02-01",
            "horizon_days": 7, "auto_generate": true, "auto_approve": false})));
    }

    #[test]
    fn writing_and_approving_variants_are_off_until_chosen() {
        let mut f = filled();
        assert!(!f.auto_generate && !f.auto_approve);
        assert!(send(&f).get("auto_generate").is_none() && send(&f).get("auto_approve").is_none());
        f.set_auto_generate(true);
        f.set_auto_approve(true);
        for step in [Step::Preview, Step::Save] {
            let body = f.request(step).unwrap().1;
            assert_eq!((&body["auto_generate"], &body["auto_approve"]), (&json!(true), &json!(true)));
        }
    }

    #[test]
    fn an_edit_sends_the_variant_switches_only_when_changed() {
        let mut f = Form::edit(&stored(consent())).unwrap();
        assert!(f.auto_generate && !f.auto_approve);
        f.set_auto_approve(true);
        assert_eq!(send(&f), json!({"id": 9, "auto_approve": true}));
        let preview = f.request(Step::Preview).unwrap().1;
        assert_eq!((&preview["auto_generate"], &preview["auto_approve"]), (&json!(true), &json!(true)));
        f.set_auto_approve(false);
        f.set_auto_generate(false);
        assert_eq!(send(&f), json!({"id": 9, "auto_generate": false}));
        f.set_auto_generate(true);
        assert_eq!(f.request(Step::Save), Err("Nothing has changed.".into()));
    }

    #[test]
    fn a_variant_switch_makes_the_preview_stale() {
        let mut f = filled();
        let (_, _, stamp) = f.begin(Step::Preview).unwrap();
        f.answered(stamp, Step::Preview, Ok(reply()));
        f.set_auto_generate(true);
        assert_eq!(f.preview, None);
    }

    fn reply() -> Value {
        json!({"total": 101, "occurrences": [
            {"local_date": "2027-01-02", "local_time": "18:00", "account_id": 1, "account": "@a", "verdict": "ok", "variant_title": "Hook", "reason": null},
            {"local_date": "2027-01-03", "local_time": "18:00", "account_id": 4, "account": null, "verdict": "skipped", "variant_title": null, "reason": "no variant available"}]})
    }

    #[test]
    fn saving_needs_a_preview_of_the_current_form() {
        let mut f = filled();
        assert_eq!(f.begin(Step::Save), None);
        let (command, _, stamp) = f.begin(Step::Preview).unwrap();
        assert_eq!((command, f.busy), ("campaign.preview", Some(Step::Preview)));
        assert_eq!(f.begin(Step::Preview), None);
        assert_eq!(f.answered(stamp, Step::Preview, Ok(reply())), Outcome::Previewed);
        let preview = f.preview.clone().unwrap();
        assert_eq!(preview.total, 101);
        assert_eq!(preview.rows, [("2027-01-02 18:00 · @a".to_owned(), "Hook".to_owned()), ("2027-01-03 18:00 · Account #4".into(), "Skipped: no variant available".into())]);
        f.set_text(Field::Name, "Other");
        assert_eq!((f.preview.clone(), f.begin(Step::Save)), (None, None));
    }

    #[test]
    fn replies_about_an_older_form_are_ignored() {
        let mut f = filled();
        let (_, _, stamp) = f.begin(Step::Preview).unwrap();
        f.set_text(Field::Name, "Other");
        assert_eq!(f.busy, None);
        assert_eq!(f.answered(stamp, Step::Preview, Ok(reply())), Outcome::Ignored);
        assert_eq!(f.preview, None);
        let (_, _, stamp) = f.begin(Step::Preview).unwrap();
        assert_eq!(filled().answered(stamp, Step::Preview, Ok(reply())), Outcome::Ignored);
    }

    #[test]
    fn errors_are_the_daemons_own_words_and_a_save_locks_the_form() {
        let mut f = filled();
        let (_, _, stamp) = f.begin(Step::Preview).unwrap();
        assert_eq!(f.answered(stamp, Step::Preview, Err("times must not repeat.".into())), Outcome::Failed);
        assert_eq!((f.error.as_deref(), f.busy), (Some("times must not repeat."), None));
        let (_, _, stamp) = f.begin(Step::Preview).unwrap();
        f.answered(stamp, Step::Preview, Ok(reply()));
        let (command, _, stamp) = f.begin(Step::Save).unwrap();
        assert_eq!(command, "campaign.create");
        f.set_text(Field::Name, "Typed while saving");
        assert_eq!(f.text(Field::Name), "  Night  ");
        assert_eq!(f.answered(stamp, Step::Save, Ok(json!({"id": 1}))), Outcome::Saved);
    }
}
