//! The chat agent's generic tool, `pusher {command, args}`: any daemon command the app can run,
//! through the same in-process path the socket uses (`flow::command`, and the slot commands of
//! `control::handle`), with the chat's workspace forced.
//!
//! One table, [`COMMANDS`], says what is allowed, how the workspace is forced, which commands
//! only run when the owner's message asks for them, which are long, and how the prompt documents
//! them. A new daemon command is added here and nowhere else; `every_daemon_command_is_allowed_or_denied`
//! fails until it is. What is not allowed is in [`DENIED`], each with its reason.

use crate::agent::{Ctx, Fail, Out};
use crate::flow;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long the loop waits for one long command before it reports the step as still going.
pub(crate) const DEFAULT_LONG_WAIT_SECS: u64 = 900;
pub(crate) static LONG_WAIT_SECS: AtomicU64 = AtomicU64::new(DEFAULT_LONG_WAIT_SECS);
const MAX_PATHS: usize = 50;

/// How the chat's workspace reaches the command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The command takes `workspace`: it is set to the chat's, whatever the model wrote.
    Ws,
    /// The command has no workspace (accounts, models, usage): the field is dropped.
    Global,
    /// The command names a workspace in `id`: it is the chat's.
    OwnId,
    /// The command names a workspace in `workspace`: it is the chat's.
    OwnWorkspace,
}

/// What the owner's message must ask for before the command runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Gate {
    Open,
    /// Emptying the trash for good.
    Trash,
    /// Anything that posts outside Pusher.
    Publish,
    /// Removing, cancelling or unlinking something.
    Remove,
}

pub(crate) struct Cmd {
    pub name: &'static str,
    pub scope: Scope,
    pub gate: Gate,
    /// Runs for minutes: the loop waits on a thread and shows progress.
    pub long: bool,
    pub args: &'static str,
    pub result: &'static str,
}

const fn c(name: &'static str, scope: Scope, gate: Gate, long: bool, args: &'static str, result: &'static str) -> Cmd {
    Cmd { name, scope, gate, long, args, result }
}

use Gate::{Open, Publish, Remove, Trash};
use Scope::{Global, OwnId, OwnWorkspace, Ws};

/// Every command the agent may run.
pub(crate) const COMMANDS: &[Cmd] = &[
    // --- the media library: folders, rename, move, trash ---
    c("library.list", Ws, Open, false, "{}", "{folders:[{path,name}], media:[{path,name,kind:image|video|audio,size}]} (paths relative to the library)"),
    c("library.create_folder", Ws, Open, false, "{parent?: \"\" or a folder path, name}", "{path}"),
    c("library.rename", Ws, Open, false, "{path, name}", "{path, renamed}"),
    c("library.move", Ws, Open, false, "{path, to: destination folder path, \"\" is the library root}", "{path}"),
    c("library.delete", Ws, Open, false, "{path}: a file or a folder goes to the trash, recoverable", "{trashed:{id,original,deleted_at,kind}}"),
    c("library.trash_list", Ws, Open, false, "{}", "{items:[{id,original,deleted_at,kind}]}"),
    c("library.restore", Ws, Open, false, "{id: a trash id}", "{path}"),
    c("library.empty_trash", Ws, Trash, false, "{}: deletes the trash for good", "{removed}"),
    // --- photos and stills ---
    c("photos.create", Ws, Open, true, "{description, count?: 1-10 (1), folder?: library folder (the root), size?: \"1024x1536\" (any WxH, multiples of 16), quality?: low|medium|high|auto, format?: png|jpeg|webp (png)}: OpenAI image model of the Photos creator role", "{photos:[library paths], paths:[files], folder, model, size, format}"),
    c("still.render", Ws, Open, true, "{html | template_id | variant_id (one of them), text?, photos?: [library photo paths], size?: \"1080x1920\" | width+height, format?: jpeg|png|webp (jpeg), folder: library folder, name?}", "{path, width, height, format}"),
    c("still.render_variants", Ws, Open, true, "{template_id, variant_ids?: [ids] (all not discarded), size?|width+height, format?, folder}", "{photos:[{variant_id,path,width,height,format}]}"),
    c("photo_template.create", Ws, Open, false, "{name, notes?, folder?: library folder | photos?: [library photo paths], count, html?: page with {{photo1}}…, gap?, background?, text_position?, width?, height?}", "{id, photos, count}"),
    c("photo_variant.add", Ws, Open, false, "{template_id, variants:[{title?, text}] | title?, text}", "{ids}"),
    c("photo_variants.generate", Ws, Open, false, "{template_id, count (1-10), guidance?}: the Variant writer writes the texts", "{job}: follow with ai.job"),
    // --- TikTok photo posts ---
    c("publish.photos", Ws, Publish, false, "{account_id, photos:[library JPEG/WebP paths, 1-35, in order], title?, description?, privacy_level (e.g. SELF_ONLY, PUBLIC_TO_EVERYONE), cover_index?, disable_comment?, auto_add_music?, brand_content_toggle?, brand_organic_toggle?, ai_label? (true)}: refused with what is missing when the account has no verified photo address", "{job}: follow with publish.photos_status"),
    c("publish.photos_status", Ws, Open, false, "{job}", "{job, state: running|done|failed, error, publish_id, post_ids}"),
    // --- templates, variants, schedule ---
    c("template.create", Ws, Open, false, "{name, notes?, media?: [absolute paths]}", "{id}"),
    c("template.list", Ws, Open, false, "{}", "{templates:[{id,name,notes,media,status,kind,analysis,photo}]}"),
    c("template.get", Ws, Open, false, "{id}", "template"),
    c("template.analyze", Ws, Open, false, "{id}", "{job}: follow with ai.job"),
    c("variants.generate", Ws, Open, false, "{template_id, count (1-10)}", "{job}: follow with ai.job"),
    c("variants.list", Ws, Open, false, "{template_id?}", "{variants:[{id,template_id,title,brief,status,slot_id,slot,publish,metrics}]}"),
    c("variant.set_status", Ws, Open, false, "{id, status: draft|approved|discarded}", "{}"),
    c("variant.schedule", Ws, Open, false, "{id, account_id, at: unix seconds, local_hour: 0-23, auto_publish?}", "{slot_id,…}"),
    c("variant.unschedule", Ws, Open, false, "{id}", "{}"),
    c("slots.overview", Ws, Open, false, "{from?, to?: unix seconds}", "{slots:[…]}"),
    c("slot.set_auto_publish", Ws, Publish, false, "{id, auto_publish: {privacy_level, caption?, …} | null}", "{}"),
    c("slot.publish", Ws, Publish, false, "{id, privacy_level, caption?, disable_comment?, disable_duet?, disable_stitch?, ai_label?}: posts a rendered slot now", "{publish}"),
    c("publish.status", Ws, Open, false, "{slot_id}", "{status,publish_id,privacy,error,retry}"),
    c("slot.list", Ws, Open, false, "{from?, to?}", "{slots}"),
    c("slot.get", Ws, Open, false, "{id}", "slot"),
    c("slot.cancel", Ws, Remove, false, "{id}", "{}"),
    c("slot.reschedule", Ws, Open, false, "{id, at, local_hour}", "{}"),
    c("slot.mark_published", Ws, Open, false, "{id}: the owner confirms it was posted", "{}"),
    // --- campaigns and experiments ---
    c("campaign.create", Ws, Open, false, "{name, template_id, accounts, times, every_days|weekdays, …} as the create_campaign tool", "{id}"),
    c("campaign.list", Ws, Open, false, "{}", "{campaigns}"),
    c("campaign.get", Ws, Open, false, "{id, limit?}", "campaign"),
    c("campaign.update", Ws, Open, false, "{id, …fields to change}", "{}"),
    c("campaign.pause", Ws, Open, false, "{id}", "{}"),
    c("campaign.resume", Ws, Open, false, "{id}", "{}"),
    c("campaign.remove", Ws, Remove, false, "{id}", "{}"),
    c("campaign.preview", Ws, Open, false, "as campaign.create", "{plan}"),
    c("experiment.create", Ws, Open, false, "as the create_experiment tool", "{id,posts}"),
    c("experiment.preview", Ws, Open, false, "as the create_experiment tool", "{ok,posts,arms}"),
    c("experiment.list", Ws, Open, false, "{}", "{experiments}"),
    c("experiment.get", Ws, Open, false, "{id}", "experiment"),
    c("experiment.cancel", Ws, Remove, false, "{id}", "{}"),
    c("experiment.promote", Ws, Open, false, "{id, count?}", "{…}"),
    // --- metrics, usage, board ---
    c("metrics.post", Ws, Open, false, "{slot_id}", "report"),
    c("metrics.overview", Ws, Open, false, "{since?: unix seconds}", "overview"),
    c("usage.summary", Global, Open, false, "{since?}", "{rows}"),
    c("usage.daily", Global, Open, false, "{since?, offset?}", "{rows}"),
    c("board.get", Ws, Open, false, "{}", "{columns}"),
    c("ai.job", Ws, Open, false, "{id}", "{id,kind,ref_id,state: queued|running|done|failed,error}"),
    // --- accounts ---
    c("account.add", Ws, Open, false, "{handle, note?, hue?, network?: tiktok|instagram|youtube}", "{id}"),
    c("account.list", Ws, Open, false, "{}", "{accounts:[{id,handle,network,auth_state,readiness,…}]} (this workspace's)"),
    c("account.update", Global, Open, false, "{id, note?, hue?}", "{}"),
    c("account.remove", Global, Remove, false, "{id}", "{warning}"),
    c("account.set_oauth", Global, Open, false, "{id, client_key, client_secret, redirect_uri? (Instagram), public_base_url?/public_port? (Instagram), photo_base_url?/photo_port? (TikTok photo posts: the https address verified in TikTok for Developers and the local port it forwards to; alone it changes only the address)}", "{}"),
    c("account.clear_oauth", Global, Remove, false, "{id}", "{}"),
    c("account.link_start", Global, Open, false, "{id, scopes?}", "{url,…}: the owner opens it"),
    c("account.link_finish", Global, Open, false, "{id, url}", "{…}"),
    c("account.link_status", Global, Open, false, "{id}", "{state,…}"),
    c("account.link_cancel", Global, Open, false, "{id}", "{}"),
    c("account.unlink", Global, Remove, false, "{id}", "{warning}"),
    c("account.refresh_profile", Global, Open, false, "{id}", "{}"),
    c("account.creator_info", Global, Open, false, "{id}", "{username,privacy_options,…}"),
    c("network.list", Global, Open, false, "{}", "{networks}"),
    // --- workspaces (this one) ---
    c("workspace.list", Global, Open, false, "{}", "{workspaces}"),
    c("workspace.get", OwnId, Open, false, "{}: this workspace", "workspace"),
    c("workspace.rename", OwnId, Open, false, "{name}: this workspace", "{}"),
    c("workspace.link_account", OwnWorkspace, Open, false, "{account}: to this workspace", "{}"),
    c("workspace.unlink_account", OwnWorkspace, Remove, false, "{account}: from this workspace", "{}"),
    // --- models ---
    c("models.get", Global, Open, false, "{}", "{assignments:[{role,provider,model}], has_key:{openai}, image_models}"),
    c("models.set", Global, Open, false, "{role: template_analyst|variant_writer|planner|photos-creator, provider: claude|opencode|openai, model}", "{}"),
    c("models.suggest", Global, Open, false, "{provider}", "{models}"),
    c("models.test", Ws, Open, false, "{provider, model}", "{job}"),
];

/// What the agent cannot run, and why. Said to the model when it tries.
pub(crate) const DENIED: &[(&str, &str)] = &[
    ("models.set_key", "the owner types API keys in Models; they never pass through the chat"),
    ("models.clear_key", "the owner removes API keys in Models"),
    ("chat.agent", "that is this chat itself"),
    ("chat.plan", "the owner's calendar planner; plan with your own tools (variant.schedule, create_campaign)"),
    ("plan.get", "belongs to the calendar planner"),
    ("plan.accept", "belongs to the calendar planner"),
    ("agent.get", "that is this chat's own progress"),
    ("workspace.create", "the owner creates workspaces in Workspaces"),
    ("workspace.remove", "the owner removes workspaces in Workspaces"),
    ("slot.add", "slots come from variant.schedule"),
    ("slot.discard", "use slot.cancel"),
    ("slot.run_now", "use slot.reschedule"),
    ("rules.check", "variant.schedule applies the rules itself"),
    ("ping", "daemon control"),
    ("enqueue", "daemon control"),
    ("status", "daemon control"),
    ("shutdown", "daemon control"),
];

pub(crate) fn find(name: &str) -> Option<&'static Cmd> {
    COMMANDS.iter().find(|c| c.name == name)
}

// ----------------------------------------------------------------- prompt --

/// The part of the agent's prompt that documents the `pusher` tool, generated from the table.
pub(crate) fn prompt_section() -> String {
    let mut out = String::from(
        "- pusher {command, args}: runs ANY Pusher command (the same ones the app runs) on this workspace; the workspace is always this chat's. \
Combine commands, in as many rounds as you need, to do whatever the owner asks, in the format they ask for (size, aspect ratio, file type jpeg/png/webp, still photo or video): \
make photos, put them in a folder, build a template from a folder, write variants with their own text, render them as photos, post them, rename, move or delete media. \
Paths in the library are relative to it (\"fitness-img/photo.png\"); results list real files that the owner sees as media in the card. \
A command that fails returns its reason: fix it and try again, never give up on a request that some combination of commands can do. \
Rules: delete always goes to the trash (library.delete) and can be restored (library.restore); library.empty_trash runs only when the owner's message asks to empty the trash; \
publishing (publish.photos, slot.publish, auto_publish) runs only when the owner's message asks to post, and you say in your reply exactly what you posted and where; \
removing or cancelling something (marked remove) runs only when the owner asks for it; TikTok posts need an explicit privacy_level, and only SELF_ONLY for an app that is not audited. \
If a command is refused because an account has no verified photo address, say exactly what the refusal says is missing. Not allowed: ",
    );
    out.push_str(&DENIED.iter().take(2).map(|(n, why)| format!("{n} ({why})")).collect::<Vec<_>>().join("; "));
    out.push_str(" and daemon control.\nCommands (args → result):\n");
    for cmd in COMMANDS {
        let mark = match cmd.gate {
            Gate::Open => "",
            Gate::Trash => " [only when the owner asks to empty the trash]",
            Gate::Publish => " [only when the owner asks to post]",
            Gate::Remove => " [remove: only when the owner asks]",
        };
        let long = if cmd.long { " [takes a while]" } else { "" };
        out.push_str(&format!("  · {} {} → {}{mark}{long}\n", cmd.name, cmd.args, cmd.result));
    }
    out
}

// ------------------------------------------------------------------ gates --

fn contains_any(message: &str, words: &[&str]) -> bool {
    let m = message.to_lowercase();
    words.iter().any(|w| m.contains(w))
}

/// Whether the owner's own message asks for what `gate` guards.
pub(crate) fn asks(message: &str, gate: Gate) -> bool {
    match gate {
        Gate::Open => true,
        Gate::Trash => contains_any(message, &["trash", "papelera", "vaci", "empty", "basura"]),
        Gate::Publish => contains_any(message, &["tiktok", "publi", "sube", "subi", "subí", "upload", "post", "carrusel", "carousel", "instagram", "youtube", "envía", "envia", "send"]),
        Gate::Remove => contains_any(message, &["delete", "remove", "elimin", "borr", "quita", "cancel", "unlink", "desvincul", "desconect", "disconnect"]),
    }
}

fn gate_text(gate: Gate) -> &'static str {
    match gate {
        Gate::Open => "",
        Gate::Trash => "emptying the trash for good",
        Gate::Publish => "posting",
        Gate::Remove => "removing or cancelling",
    }
}

// ------------------------------------------------------------------- call --

fn call_once(store: &flow::Shared, runner: &flow::Runner, name: &str, body: &str) -> Result<Value, String> {
    if name.starts_with("slot.") {
        let reply = crate::control::handle(store, &format!("{name} {body}"));
        return match reply.strip_prefix("ok ") {
            Some(v) => serde_json::from_str(v).map_err(|e| e.to_string()),
            None => Err(reply.strip_prefix("error: ").unwrap_or(&reply).to_owned()),
        };
    }
    flow::command(store, runner, name, body).unwrap_or_else(|| Err("unknown command".into()))
}

/// Run on a thread so the loop can show progress; it waits at most `LONG_WAIT_SECS`.
fn call_long(ctx: &Ctx, step: i64, name: &str, body: String) -> Result<Value, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (store, runner, cmd) = (ctx.store.clone(), ctx.runner.clone(), name.to_owned());
    std::thread::spawn(move || {
        let _ = tx.send(call_once(&store, &runner, &cmd, &body));
    });
    let started = Instant::now();
    let limit = Duration::from_secs(LONG_WAIT_SECS.load(Ordering::Relaxed));
    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(done) => return done,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(format!("{name} stopped without an answer.")),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let secs = started.elapsed().as_secs();
                if started.elapsed() >= limit {
                    return Err(format!("{name} is still running after {secs} s. It keeps going in the background; look at the library or the jobs later instead of repeating it."));
                }
                ctx.update(step, "running", Some(&format!("Working… {secs} s")), None);
            }
        }
    }
}

const MEDIA_EXTENSIONS: [&str; 9] = ["png", "jpg", "jpeg", "webp", "gif", "mp4", "mov", "webm", "m4v"];

/// Files a result names (`path`, `paths`, `photos`, `output`, `file`, `files`) that exist as media: absolute, or inside the library.
fn collect_paths(v: &Value, library: Option<&std::path::Path>, out: &mut Vec<PathBuf>) {
    match v {
        Value::Object(o) => {
            for (k, val) in o {
                if matches!(k.as_str(), "path" | "paths" | "photos" | "output" | "file" | "files") {
                    take_strings(val, library, out);
                }
                collect_paths(val, library, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_paths(x, library, out)),
        _ => {}
    }
}

fn take_strings(v: &Value, library: Option<&std::path::Path>, out: &mut Vec<PathBuf>) {
    match v {
        Value::String(s) if !s.is_empty() && s.len() < 1024 => {
            let p = PathBuf::from(s);
            let full = if p.is_absolute() { Some(p) } else { library.map(|l| l.join(&p)) };
            if let Some(full) = full.filter(|f| f.is_file() && !f.components().any(|c| c.as_os_str() == "..")) {
                let media = full.extension().and_then(|e| e.to_str()).is_some_and(|e| MEDIA_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
                if media && out.len() < MAX_PATHS && !out.contains(&full) {
                    out.push(full);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| take_strings(x, library, out)),
        Value::Object(o) => {
            if let Some(p) = o.get("path") {
                take_strings(p, library, out);
            }
        }
        _ => {}
    }
}

/// The `pusher` tool.
pub(crate) fn run(ctx: &Ctx, step: i64, a: &Value) -> Out {
    let name = a.get("command").and_then(Value::as_str).ok_or("command must be a string, one of the commands listed under the pusher tool")?.trim().to_owned();
    let mut args = match a.get("args") {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::Object(o)) => o.clone(),
        Some(_) => return Err("args must be an object".into()),
    };
    if let Some((_, why)) = DENIED.iter().find(|(n, _)| *n == name) {
        return Err(format!("{name} is not available to the agent: {why}.").into());
    }
    let Some(cmd) = find(&name) else {
        return Err(format!("Unknown command {name:?}. Use one of the commands listed under the pusher tool in the prompt (for example library.list, photos.create, still.render, publish.photos).").into());
    };
    if cmd.gate != Gate::Open && !asks(&ctx.message, cmd.gate) {
        return Err(format!(
            "{name} is not run now: it means {} and the owner's message did not ask for that. Say in your reply what you would do and ask the owner to confirm.",
            gate_text(cmd.gate)
        )
        .into());
    }
    if args.get("auto_publish").is_some_and(|v| !v.is_null() && *v != json!(false)) && !asks(&ctx.message, Gate::Publish) {
        return Err("auto_publish means posting without the owner pressing a button, and the owner's message did not ask to post. Leave it out and say what you would do.".into());
    }
    match cmd.scope {
        Ws => {
            args.insert("workspace".into(), json!(ctx.ws));
        }
        Global => {
            args.remove("workspace");
        }
        OwnId => {
            args.insert("id".into(), json!(ctx.ws));
        }
        OwnWorkspace => {
            args.insert("workspace".into(), json!(ctx.ws));
        }
    }
    let body = Value::Object(args).to_string();
    let done = if cmd.long { call_long(ctx, step, &name, body) } else { call_once(&ctx.store, &ctx.runner, &name, &body) };
    let result = done.map_err(|e| Fail { msg: format!("{name}: {e}"), data: Some(json!({"command": name, "error": e})) })?;
    let library = crate::still::workspace_dirs(&ctx.store, ctx.ws).ok().map(|d| d.0);
    let mut paths = Vec::new();
    collect_paths(&result, library.as_deref(), &mut paths);
    let detail = if paths.is_empty() { format!("{name} done") } else { format!("{name}: {} file(s)", paths.len()) };
    Ok((Some(detail), json!({"command": name, "paths": paths, "result": result})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_has_no_duplicates_and_nothing_is_both_allowed_and_denied() {
        for (i, c) in COMMANDS.iter().enumerate() {
            assert!(COMMANDS[i + 1..].iter().all(|d| d.name != c.name), "{} twice", c.name);
            assert!(DENIED.iter().all(|(n, _)| *n != c.name), "{} is allowed and denied", c.name);
        }
    }

    #[test]
    fn every_daemon_command_is_allowed_or_denied() {
        let net = ["account.link_finish", "network.list"];
        let known = flow::OURS.iter().chain(crate::still::OURS.iter()).chain(net.iter());
        for name in known {
            assert!(find(name).is_some() || DENIED.iter().any(|(n, _)| n == name), "{name} is neither in agent_commands::COMMANDS nor in DENIED");
        }
        for c in COMMANDS {
            let slot = c.name.starts_with("slot.") && !flow::OURS.contains(&c.name);
            assert!(slot || flow::OURS.contains(&c.name) || crate::still::OURS.contains(&c.name) || net.contains(&c.name), "{} is not a daemon command", c.name);
        }
    }

    #[test]
    fn intent_words_are_read_from_the_owners_message() {
        assert!(asks("vacía la papelera", Gate::Trash) && !asks("borra la foto uno", Gate::Trash));
        assert!(asks("sube a tiktok el carrusel", Gate::Publish) && !asks("creame 3 imagenes", Gate::Publish));
        assert!(asks("elimina la cuenta", Gate::Remove) && !asks("hola", Gate::Remove));
    }
}
