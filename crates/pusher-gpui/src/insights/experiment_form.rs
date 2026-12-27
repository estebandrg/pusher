//! The "new experiment" form, without any drawing: what was typed and chosen, the request it
//! makes, and the preview that request must have before the experiment can be created.

use super::hours::with_hour;
use crate::flow_model::{
    AccountView, CreatorUi, consent_fields, fixed_privacy_choices, is_tiktok, parse_variants, privacy_label, publish_gate,
};
use serde_json::{Value, json};

pub(crate) const MAX_ARMS: usize = 4;
const MAX_VARIANTS: usize = 6;
const MAX_ACCOUNTS: usize = 6;
const MAX_TIMES: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Field {
    Name,
    Label(usize),
    Times,
    StartsOn,
    Zone,
    Caption,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Arm {
    pub label: String,
    pub variants: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Draft {
    pub name: String,
    pub arms: Vec<Arm>,
    pub accounts: Vec<i64>,
    pub times: String,
    pub engagement: bool,
    pub starts_on: String,
    pub time_zone: String,
    pub auto: bool,
    pub privacy: Option<String>,
    pub caption: String,
    pub ai: bool,
    pub consent: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Preview {
    pub ok: bool,
    pub rows: Vec<Row>,
    /// "A: 2 posts · @me 2 · 12:00 1, 18:00 1".
    pub arms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    pub text: String,
    pub ok: bool,
    pub verdict: String,
}

/// What a reply must still match to be used: the workspace, the form and its revision.
pub(crate) type Ticket = (i64, u64, u64);

pub(crate) struct Form {
    workspace: i64,
    id: u64,
    revision: u64,
    draft: Draft,
    preview: Option<(Value, Preview)>,
    pub error: Option<String>,
    pub pending: bool,
}

impl Form {
    pub fn new(workspace: i64, id: u64, time_zone: String) -> Self {
        let arm = |label: &str| Arm { label: label.into(), variants: vec![] };
        let draft = Draft { name: String::new(), arms: vec![arm("A"), arm("B")], accounts: vec![], times: String::new(), engagement: false,
            starts_on: String::new(), time_zone, auto: false, privacy: None, caption: String::new(), ai: true, consent: false };
        Self { workspace, id, revision: 0, draft, preview: None, error: None, pending: false }
    }
    pub fn workspace(&self) -> i64 { self.workspace }
    pub fn draft(&self) -> &Draft { &self.draft }
    pub fn ticket(&self) -> Ticket { (self.workspace, self.id, self.revision) }
    pub fn preview(&self) -> Option<&Preview> { self.preview.as_ref().map(|(_, p)| p) }
    pub fn text(&self, field: Field) -> &str {
        match field {
            Field::Name => &self.draft.name,
            Field::Label(i) => self.draft.arms.get(i).map_or("", |a| &a.label),
            Field::Times => &self.draft.times,
            Field::StartsOn => &self.draft.starts_on,
            Field::Zone => &self.draft.time_zone,
            Field::Caption => &self.draft.caption,
        }
    }
    /// Every change goes through here: the preview and the consent were for the form as it was.
    pub fn edit(&mut self, change: impl FnOnce(&mut Draft)) {
        change(&mut self.draft);
        self.draft.consent = false;
        self.changed();
    }
    pub fn consent(&mut self) {
        self.draft.consent = !self.draft.consent;
        self.changed();
    }
    fn changed(&mut self) {
        self.revision += 1;
        self.preview = None;
        self.error = None;
        self.pending = false;
    }
    pub fn type_into(&mut self, field: Field, change: impl FnOnce(&mut String)) {
        self.edit(|d| match field {
            Field::Name => change(&mut d.name),
            Field::Label(i) => {
                if let Some(a) = d.arms.get_mut(i) {
                    change(&mut a.label);
                }
            }
            Field::Times => change(&mut d.times),
            Field::StartsOn => change(&mut d.starts_on),
            Field::Zone => change(&mut d.time_zone),
            Field::Caption => change(&mut d.caption),
        });
    }
    /// Add a suggested hour to the typed times, if there is room for it.
    pub fn add_hour(&mut self, hour: u8) {
        let typed = &self.draft.times;
        if typed.split([',', ' ']).filter(|t| !t.is_empty()).count() >= MAX_TIMES {
            return;
        }
        if let Some(times) = with_hour(typed, hour) {
            self.edit(|d| d.times = times);
        }
    }
    pub fn toggle_variant(&mut self, arm: usize, id: i64) {
        let taken = self.draft.arms.iter().enumerate().any(|(i, a)| i != arm && a.variants.contains(&id));
        let Some(now) = self.draft.arms.get(arm).map(|a| &a.variants) else { return };
        if taken || (!now.contains(&id) && now.len() >= MAX_VARIANTS) {
            return;
        }
        self.edit(|d| toggle(&mut d.arms[arm].variants, id));
    }
    pub fn toggle_account(&mut self, id: i64) {
        if !self.draft.accounts.contains(&id) && self.draft.accounts.len() >= MAX_ACCOUNTS {
            return;
        }
        // Who can see a post was chosen for the accounts as they were.
        self.edit(|d| {
            toggle(&mut d.accounts, id);
            d.privacy = None;
        });
    }
    pub fn add_arm(&mut self) {
        if self.draft.arms.len() >= MAX_ARMS {
            return;
        }
        let label = ["A", "B", "C", "D", "E", "F", "G"].into_iter().find(|l| !self.draft.arms.iter().any(|a| a.label.trim().eq_ignore_ascii_case(l))).unwrap_or_default();
        self.edit(|d| d.arms.push(Arm { label: label.into(), variants: vec![] }));
    }
    pub fn remove_arm(&mut self, arm: usize) {
        if self.draft.arms.len() > 2 && arm < self.draft.arms.len() {
            self.edit(|d| {
                d.arms.remove(arm);
            });
        }
    }
    /// The body of `experiment.preview` and `experiment.create`, or what is still missing.
    pub fn request(&self, auto: &Auto) -> Result<Value, String> {
        let d = &self.draft;
        let name = d.name.trim();
        if name.is_empty() {
            return Err("Give the experiment a name.".into());
        }
        let mut labels: Vec<String> = Vec::new();
        for arm in &d.arms {
            let label = arm.label.trim();
            if label.is_empty() {
                return Err("Every group needs a label.".into());
            }
            if labels.contains(&label.to_lowercase()) {
                return Err("Group labels must not repeat.".into());
            }
            labels.push(label.to_lowercase());
            if arm.variants.is_empty() {
                return Err(format!("Choose at least one variant for group {label}."));
            }
        }
        if d.accounts.is_empty() {
            return Err("Choose at least one account.".into());
        }
        let times = times(&d.times)?;
        let zone = d.time_zone.trim();
        if zone.is_empty() {
            return Err("Write a time zone, for example America/Bogota.".into());
        }
        let arms: Vec<Value> = d.arms.iter().map(|a| json!({"label": a.label.trim(), "variant_ids": a.variants})).collect();
        let mut body = json!({"name": name, "arms": arms, "accounts": d.accounts, "times": times, "time_zone": zone,
            "metric": if d.engagement { "engagement" } else { "views" }});
        let starts_on = d.starts_on.trim();
        if !starts_on.is_empty() {
            if starts_on.parse::<jiff::civil::Date>().is_err() || starts_on.len() != 10 {
                return Err("Write the start date as YYYY-MM-DD, or leave it empty.".into());
            }
            body["starts_on"] = json!(starts_on);
        }
        if d.auto {
            body["auto_publish"] = self.auto_publish(auto)?;
        }
        Ok(body)
    }
    fn auto_publish(&self, auto: &Auto) -> Result<Value, String> {
        let d = &self.draft;
        let choices = auto.choices(&d.accounts)?;
        let privacy = d.privacy.as_deref().filter(|p| choices.iter().any(|(l, _)| l == p)).ok_or("To publish automatically, choose who can see the posts.")?;
        if !d.consent {
            return Err("Confirm that these posts publish automatically.".into());
        }
        let chosen: Vec<&AccountView> = auto.accounts.iter().filter(|a| d.accounts.contains(&a.id)).collect();
        let creators: Vec<&CreatorUi> = auto.creators.iter().filter(|c| d.accounts.contains(&c.account_id)).collect();
        let allow = [!creators.iter().any(|c| c.comment_disabled), !creators.iter().any(|c| c.duet_disabled), !creators.iter().any(|c| c.stitch_disabled)];
        // One object serves every account, so it carries each field some chosen network has.
        let network = ["tiktok", "youtube"].into_iter().find(|n| chosen.iter().any(|a| if *n == "tiktok" { is_tiktok(&a.network) } else { a.network == *n })).unwrap_or("instagram");
        Ok(consent_fields(network, privacy, &d.caption, allow, d.ai))
    }
    /// Take the answer to `experiment.preview`, unless it is about something no longer on screen.
    pub fn previewed(&mut self, ticket: Ticket, workspace: i64, asked: Value, reply: Result<Value, String>) {
        if ticket != self.ticket() {
            return;
        }
        // Answered or not, nothing is being waited for any more.
        self.pending = false;
        if workspace != self.workspace {
            return;
        }
        match reply.and_then(|v| read_preview(&v).ok_or_else(|| "The preview could not be read.".to_owned())) {
            Ok(p) => {
                self.preview = Some((asked, p));
                self.error = None;
            }
            Err(e) => {
                self.preview = None;
                self.error = Some(e);
            }
        }
    }
    /// The previewed request, when every post of it was accepted.
    pub fn creatable(&self) -> Option<&Value> {
        self.preview.as_ref().filter(|(_, p)| p.ok).map(|(body, _)| body)
    }
}

fn toggle(list: &mut Vec<i64>, id: i64) {
    match list.iter().position(|x| *x == id) {
        Some(at) => {
            list.remove(at);
        }
        None => list.push(id),
    }
}

/// 2-6 local `HH:MM`, each in a different hour, sorted.
fn times(typed: &str) -> Result<Vec<String>, String> {
    let wrong = || format!("Write 2-{MAX_TIMES} times as HH:MM in different hours, for example 12:00, 18:00.");
    let mut all = Vec::new();
    for t in typed.split([',', ' ']).filter(|t| !t.is_empty()) {
        let (h, m) = t.split_once(':').ok_or_else(wrong)?;
        let two = |s: &str, below: u8| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u8>().is_ok_and(|n| n < below);
        if !two(h, 24) || !two(m, 60) {
            return Err(wrong());
        }
        all.push(t.to_owned());
    }
    all.sort();
    if !(2..=MAX_TIMES).contains(&all.len()) || all.windows(2).any(|w| w[0][..2] == w[1][..2]) {
        return Err(wrong());
    }
    Ok(all)
}

fn read_preview(reply: &Value) -> Option<Preview> {
    let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_owned();
    let rows = reply["posts"].as_array()?.iter().map(|p| {
        let ok = p["verdict"] == "ok";
        Row {
            text: format!("{} {} · {} · {} · {}", text(p, "local_date"), text(p, "local_time"), text(p, "label"), text(p, "variant_title"), text(p, "account")),
            ok,
            verdict: if ok { "OK".into() } else { p["reason"].as_str().unwrap_or("Refused").to_owned() },
        }
    }).collect();
    let list = |v: &Value, key: &str, name: &str| v[key].as_array().into_iter().flatten().map(|x| format!("{} {}", text(x, name), x["posts"])).collect::<Vec<_>>().join(", ");
    let arms = reply["arms"].as_array()?.iter().map(|a| {
        format!("{}: {} {} · {} · {}", text(a, "label"), a["posts"], if a["posts"] == 1 { "post" } else { "posts" }, list(a, "accounts", "account"), list(a, "times", "local_time"))
    }).collect();
    Some(Preview { ok: reply["ok"].as_bool()?, rows, arms })
}

/// What automatic publishing is decided from: the workspace's accounts and TikTok's answers about them.
#[derive(Default)]
pub(crate) struct Auto {
    pub accounts: Vec<AccountView>,
    pub creators: Vec<CreatorUi>,
}

impl Auto {
    /// The levels every chosen account offers, or why automatic publishing cannot be chosen.
    pub fn choices(&self, chosen: &[i64]) -> Result<Vec<(String, String)>, String> {
        let mut levels: Option<Vec<String>> = None;
        for id in chosen {
            let a = self.accounts.iter().find(|a| a.id == *id).ok_or("A chosen account is gone.")?;
            if a.auth_state != "linked" {
                return Err(format!("{} is not linked to {}, so it cannot publish automatically. Link it in Accounts.", a.handle, a.network_label()));
            }
            if let Some(lines) = publish_gate(a) {
                return Err(format!("{} cannot publish automatically yet. {}", a.handle, lines.join(" ")));
            }
            let own = if is_tiktok(&a.network) {
                self.creators.iter().find(|c| c.account_id == *id).ok_or_else(|| format!("Waiting for TikTok to say what {} can post.", a.handle))?.options.clone()
            } else {
                fixed_privacy_choices(&a.network).iter().map(|(l, _)| (*l).to_owned()).collect()
            };
            match &mut levels {
                None => levels = Some(own),
                Some(all) => all.retain(|l| own.contains(l)),
            }
        }
        let levels = levels.ok_or("Choose at least one account.")?;
        if levels.is_empty() {
            return Err("The chosen accounts have no visibility option in common.".into());
        }
        Ok(levels.into_iter().map(|l| { let label = privacy_label(&l).to_owned(); (l, label) }).collect())
    }
}

/// The variants an experiment can use: approved and not scheduled.
pub(crate) fn approved(reply: &Value) -> Vec<(i64, String)> {
    parse_variants(reply).into_iter().filter(|v| v.status == "approved" && v.slot_id.is_none()).map(|v| (v.id, v.title)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow_model::{parse_accounts, parse_creator};

    fn ready() -> Form {
        let mut f = Form::new(3, 1, "America/Bogota".into());
        f.edit(|d| { d.name = " Hooks ".into(); d.times = "18:00, 12:30".into(); });
        f.toggle_variant(0, 1);
        f.toggle_variant(1, 2);
        f.toggle_account(9);
        f
    }
    fn auto() -> Auto {
        let accounts = parse_accounts(&json!({"accounts": [
            {"id": 9, "handle": "@tik", "network": "tiktok", "auth_state": "linked"},
            {"id": 10, "handle": "@tube", "network": "youtube", "auth_state": "linked"},
            {"id": 11, "handle": "@off", "network": "youtube", "auth_state": "unlinked"},
            {"id": 12, "handle": "@gram", "network": "instagram", "auth_state": "linked"}]}));
        let creators = vec![parse_creator(9, &json!({"privacy_options": ["PUBLIC_TO_EVERYONE", "SELF_ONLY"], "duet_disabled": true}))];
        Auto { accounts, creators }
    }
    fn reply(ok: bool) -> Value {
        json!({"total": 2, "ok": ok, "posts": [
            {"label": "A", "variant_title": "Hook", "account": "@tik", "local_date": "2027-01-02", "local_time": "12:30", "verdict": "ok", "reason": null},
            {"label": "B", "variant_title": "Ask", "account": "@tik", "local_date": "2027-01-02", "local_time": "18:00", "verdict": if ok { "ok" } else { "refused" }, "reason": if ok { Value::Null } else { json!("rule x: no.") }}],
            "arms": [{"label": "A", "posts": 1, "accounts": [{"account": "@tik", "posts": 1}], "times": [{"local_time": "12:30", "posts": 1}, {"local_time": "18:00", "posts": 0}]}]})
    }
    fn preview(f: &mut Form, r: Result<Value, String>) {
        let body = f.request(&auto()).unwrap();
        f.previewed(f.ticket(), 3, body, r);
    }

    #[test]
    fn the_request_has_the_daemons_shape_and_auto_publish_is_absent_by_default() {
        assert_eq!(ready().request(&auto()).unwrap(), json!({"name": "Hooks", "arms": [{"label": "A", "variant_ids": [1]}, {"label": "B", "variant_ids": [2]}],
            "accounts": [9], "times": ["12:30", "18:00"], "time_zone": "America/Bogota", "metric": "views"}));
        let mut f = ready();
        f.edit(|d| { d.engagement = true; d.starts_on = "2027-02-01".into(); });
        let body = f.request(&auto()).unwrap();
        assert_eq!((body["metric"].as_str(), body["starts_on"].as_str()), (Some("engagement"), Some("2027-02-01")));
    }

    #[test]
    fn an_incomplete_form_says_what_is_missing() {
        let why = |change: fn(&mut Draft)| { let mut f = ready(); f.edit(change); f.request(&auto()).unwrap_err() };
        assert!(why(|d| d.name = "  ".into()).contains("name"));
        assert!(why(|d| d.arms[1].variants.clear()).contains("variant"));
        assert!(why(|d| d.arms[1].label = "a".into()).contains("repeat"));
        assert!(why(|d| d.arms[1].label.clear()).contains("label"));
        assert!(why(|d| d.accounts.clear()).contains("account"));
        for times in ["18:00", "18:00, 18:30", "18:00, 25:00", "18:00, 9:00", ""] {
            let mut f = ready();
            f.edit(|d| d.times = times.into());
            assert!(f.request(&auto()).unwrap_err().contains("times"), "{times}");
        }
        assert!(why(|d| d.starts_on = "tomorrow".into()).contains("YYYY-MM-DD"));
        assert!(why(|d| d.time_zone.clear()).contains("time zone"));
    }

    #[test]
    fn a_suggested_hour_is_added_only_on_request_and_within_the_limit() {
        let mut f = ready();
        assert_eq!(Form::new(3, 1, "UTC".into()).draft().times, "");
        f.add_hour(9);
        assert_eq!(f.draft().times, "18:00, 12:30, 09:00");
        let ticket = f.ticket();
        f.add_hour(12);
        assert_eq!(f.ticket(), ticket, "that hour is already there");
        for hour in 0..24 { f.add_hour(hour); }
        assert_eq!(f.draft().times.split(", ").count(), 6);
        assert!(f.request(&auto()).is_ok());
    }

    #[test]
    fn arms_stay_between_two_and_four_with_each_variant_in_one_arm() {
        let mut f = ready();
        f.remove_arm(0);
        assert_eq!(f.draft().arms.len(), 2);
        f.add_arm();
        f.add_arm();
        f.add_arm();
        assert_eq!(f.draft().arms.iter().map(|a| a.label.as_str()).collect::<Vec<_>>(), ["A", "B", "C", "D"]);
        f.toggle_variant(2, 1);
        assert!(f.draft().arms[2].variants.is_empty(), "already in the first arm");
        for id in 10..20 { f.toggle_variant(2, id); }
        assert_eq!(f.draft().arms[2].variants.len(), 6);
        f.toggle_variant(2, 10);
        assert_eq!(f.draft().arms[2].variants.len(), 5);
        f.remove_arm(1);
        assert_eq!(f.draft().arms.len(), 3);
        for id in 1..10 { f.toggle_account(id + 100); }
        assert_eq!(f.draft().accounts.len(), 6);
    }

    #[test]
    fn create_needs_an_accepted_preview_of_the_form_as_it_is() {
        let mut f = ready();
        assert!(f.creatable().is_none());
        preview(&mut f, Ok(reply(false)));
        assert!(f.creatable().is_none());
        let p = f.preview().unwrap();
        assert_eq!(p.rows[1], Row { text: "2027-01-02 18:00 · B · Ask · @tik".into(), ok: false, verdict: "rule x: no.".into() });
        assert_eq!(p.arms, ["A: 1 post · @tik 1 · 12:30 1, 18:00 0"]);
        preview(&mut f, Ok(reply(true)));
        assert_eq!(f.creatable(), Some(&f.request(&auto()).unwrap()));
        f.edit(|d| d.name.push('!'));
        assert!(f.creatable().is_none() && f.preview().is_none());
        for change in [|f: &mut Form| f.toggle_variant(0, 5), |f: &mut Form| f.toggle_account(10), |f: &mut Form| f.add_arm()] {
            preview(&mut f, Ok(reply(true)));
            change(&mut f);
            assert!(f.creatable().is_none());
            f.toggle_variant(2, 7);
        }
    }

    #[test]
    fn daemon_errors_are_shown_verbatim_and_late_replies_are_ignored() {
        let mut f = ready();
        preview(&mut f, Err("@tik is not linked to this workspace.".into()));
        assert_eq!(f.error.as_deref(), Some("@tik is not linked to this workspace."));
        assert!(f.creatable().is_none());
        let (asked, ticket) = (f.request(&auto()).unwrap(), f.ticket());
        f.previewed(ticket, 4, asked.clone(), Ok(reply(true)));
        assert!(f.preview().is_none(), "another workspace");
        f.edit(|d| d.name.push('!'));
        f.previewed(ticket, 3, asked.clone(), Ok(reply(true)));
        assert!(f.preview().is_none(), "the form changed meanwhile");
        f.previewed((3, 2, f.ticket().2), 3, asked, Ok(reply(true)));
        assert!(f.preview().is_none(), "another form");
    }

    #[test]
    fn auto_publishing_needs_its_own_explicit_choices() {
        let mut f = ready();
        f.edit(|d| d.auto = true);
        assert!(f.request(&auto()).unwrap_err().contains("who can see"));
        f.edit(|d| d.privacy = Some("SELF_ONLY".into()));
        assert!(f.request(&auto()).unwrap_err().contains("Confirm"));
        f.consent();
        assert_eq!(f.request(&auto()).unwrap()["auto_publish"], json!({"privacy_level": "SELF_ONLY", "caption": "",
            "disable_comment": false, "disable_duet": true, "disable_stitch": false, "ai_label": true}));
        f.edit(|d| d.times = "10:00, 11:00".into());
        assert!(!f.draft().consent, "a change asks again");
        f.consent();
        f.toggle_account(10);
        assert!(!f.draft().consent && f.draft().privacy.is_none());
        f.edit(|d| d.privacy = Some("FOLLOWER_OF_CREATOR".into()));
        f.consent();
        assert!(f.request(&auto()).unwrap_err().contains("who can see"), "not offered to every account");
        f.edit(|d| d.auto = false);
        assert!(f.request(&auto()).unwrap().get("auto_publish").is_none());
    }

    #[test]
    fn only_privacy_levels_every_chosen_account_offers_can_be_chosen() {
        let levels = |ids: &[i64]| auto().choices(ids).map(|c| c.into_iter().map(|(l, _)| l).collect::<Vec<_>>());
        assert_eq!(levels(&[9, 10]).unwrap(), ["PUBLIC_TO_EVERYONE", "SELF_ONLY"]);
        assert_eq!(levels(&[10, 12]).unwrap(), ["PUBLIC_TO_EVERYONE"]);
        assert!(levels(&[11]).unwrap_err().contains("@off"));
        let mut a = auto();
        a.creators.clear();
        assert!(a.choices(&[9]).unwrap_err().contains("TikTok"));
    }

    #[test]
    fn only_approved_unscheduled_variants_are_offered() {
        let list = json!({"variants": [{"id": 1, "template_id": 1, "title": "Yes", "status": "approved", "slot_id": null},
            {"id": 2, "template_id": 1, "status": "draft"}, {"id": 3, "template_id": 1, "status": "approved", "slot_id": 4}]});
        assert_eq!(approved(&list), [(1, "Yes".to_owned())]);
    }
}
