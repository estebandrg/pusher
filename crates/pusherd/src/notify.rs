//! Desktop notifications, so posts that run with the window closed do not fail
//! in silence. Best effort: without `notify-send` nothing happens.

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// Off until the service turns it on, so nothing else (tests) can reach the desktop.
static ON: AtomicBool = AtomicBool::new(false);
const MAX_BODY: usize = 300;

/// `PUSHER_NOTIFICATIONS=0` keeps the service quiet.
pub fn enable_from_env() {
    ON.store(wanted(std::env::var("PUSHER_NOTIFICATIONS").ok().as_deref()), Ordering::Relaxed);
}

fn wanted(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off" | "false"))
}

/// Titles come from models and files: no markup, no control characters, bounded.
fn plain(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = one_line.chars().filter(|c| !c.is_control()).take(MAX_BODY).collect();
    if one_line.chars().count() > MAX_BODY {
        short.push('…');
    }
    short.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn command(urgent: bool, title: &str, body: &str) -> Command {
    let mut cmd = Command::new("notify-send");
    cmd.args(["--app-name=Pusher", if urgent { "--urgency=critical" } else { "--urgency=normal" }, "--", title]).arg(plain(body));
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

fn send(urgent: bool, title: &'static str, body: String) {
    #[cfg(test)]
    SENT.lock().unwrap_or_else(|e| e.into_inner()).push((title, body.clone()));
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    // Never hold the caller (it may be the scheduler) and always reap the child.
    std::thread::spawn(move || {
        let _ = command(urgent, title, &body).status();
    });
}

#[cfg(test)]
static SENT: std::sync::Mutex<Vec<(&'static str, String)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
pub fn sent() -> Vec<(&'static str, String)> {
    SENT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn named(title: &str, account: &str) -> String {
    if title.trim().is_empty() { account.to_owned() } else { format!("{} · {account}", title.trim()) }
}

pub fn failed(title: &str, account: &str, why: &str) {
    send(true, "Post not published", format!("{}: {why}", named(title, account)));
}

pub fn published(title: &str, account: &str) {
    send(false, "Published", named(title, account));
}

/// Attempts a restart ended: the service was not running to say so then.
pub fn interrupted(store: &crate::store::Store) {
    for slot in store.list_slots().unwrap_or_default() {
        let Ok(Some(p)) = store.latest_publish(slot.id) else { continue };
        if p.status == "failed" && p.error.as_deref().is_some_and(|e| e.starts_with("Interrupted:")) && slot.state == pusher_core::slots::SlotState::Ready {
            failed(&slot.title, &slot.account, p.error.as_deref().unwrap_or_default());
        }
    }
}

/// Said the day before, while there is still time to fix it.
pub fn cannot_go_out(title: &str, account: &str, why: &str) {
    send(true, "Post cannot go out", format!("{}: {why}. Fix it in Pusher before its time.", named(title, account)));
}

/// A draft waits for the owner in the TikTok app.
pub fn draft(title: &str, account: &str) {
    send(false, "Draft in your TikTok inbox", format!("{}. Open TikTok to finish and post it.", named(title, account)));
}

pub fn relink(account: &str, network: &str) {
    send(true, "Account needs relinking", format!("{account} ({network}) no longer honours the saved authorization. Link it again in Pusher."));
}

pub fn campaign_empty(name: &str) {
    send(true, "Campaign out of variants", format!("\"{name}\" has no approved variant left for its next post."));
}

pub fn experiment_finished(verdict: &str) {
    send(false, "Experiment finished", verdict.to_owned());
}

pub fn week(posts: i64, views: i64) {
    let s = |n: i64| if n == 1 { "" } else { "s" };
    send(false, "Your week in Pusher", format!("{posts} post{} published in the last 7 days, {views} view{}.", s(posts), s(views)));
}

pub fn disk_low(free: u64) {
    // Rounded down, so it never reads as the limit it is below.
    let tenths = free / 100_000_000;
    send(true, "Disk almost full", format!("Only {}.{} GB free where Pusher keeps its data.", tenths / 10, tenths % 10));
}

/// One notice however many were missed (the computer may have been off for days).
pub fn missed(posts: &[(String, String)]) {
    match posts {
        [] => {}
        [(title, account)] => send(true, "Post missed", format!("{} did not go out at its time. Open Pusher to run, reschedule or discard it.", named(title, account))),
        many => send(true, "Posts missed", format!("{} posts did not go out at their time. Open Pusher to run, reschedule or discard them.", many.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_can_turn_it_off() {
        assert!(wanted(None) && wanted(Some("1")) && wanted(Some("")));
        assert!(!wanted(Some("0")) && !wanted(Some("off")) && !wanted(Some("false ")));
    }

    #[test]
    fn text_cannot_become_an_option_or_markup_and_is_bounded() {
        let args = |c: &Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let a = args(&command(true, "Published", "--icon=/etc/x <b>big</b>\n& more\u{7}"));
        assert_eq!(a, ["--app-name=Pusher", "--urgency=critical", "--", "Published", "--icon=/etc/x &lt;b&gt;big&lt;/b&gt; &amp; more"]);
        assert_eq!(plain(&"x".repeat(1000)).chars().count(), MAX_BODY + 1);
    }
}
