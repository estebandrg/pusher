//! Model providers, the jobs they run, and how to talk to their CLIs.
//!
//! Pure: this builds command lines and reads their output. Running the process
//! (timeouts, killing, one job at a time) lives in `pusherd`. The CLIs are the
//! owner's own `claude`, `opencode` and `codex`; nothing here knows a key or a URL.

use serde_json::Value;
use std::time::Duration;

pub const MAX_PROMPT_BYTES: usize = 100_000;
pub const MAX_MODEL_CHARS: usize = 100;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

// -------------------------------------------------------------- provider --

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    Claude,
    Opencode,
    /// The owner's Codex CLI (ChatGPT plan): only the photos-creator role uses it.
    Codex,
}

impl Provider {
    /// Every provider; each one is a CLI.
    pub const ALL: [Provider; 3] = [Provider::Claude, Provider::Opencode, Provider::Codex];

    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Opencode => "opencode",
            Provider::Codex => "codex",
        }
    }

    /// A provider by name. A name this version does not know (`openai`, from
    /// before the photos went through Codex) is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }

    /// The executable name looked up on `PATH`.
    pub fn program(self) -> &'static str {
        self.as_str()
    }

    /// Claude validates against a JSON schema itself; opencode does not, so
    /// its reply is checked here.
    pub fn enforces_schema(self) -> bool {
        matches!(self, Provider::Claude)
    }
}

// ------------------------------------------------------------------ role --

/// What a model is asked to do. Each role has its own provider and model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    TemplateAnalyst,
    VariantWriter,
    Planner,
    PhotosCreator,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::TemplateAnalyst, Role::VariantWriter, Role::Planner, Role::PhotosCreator];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::TemplateAnalyst => "template_analyst",
            Role::VariantWriter => "variant_writer",
            Role::Planner => "planner",
            Role::PhotosCreator => "photos-creator",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Role::TemplateAnalyst => "Template analyst",
            Role::VariantWriter => "Variant writer",
            Role::Planner => "Planner",
            Role::PhotosCreator => "Photos creator",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    pub role: Role,
    pub provider: Provider,
    pub model: String,
}

/// Check a role/provider/model choice: the photos-creator takes only the
/// Codex CLI; every other role takes only claude or opencode.
pub fn valid_assignment(role: Role, provider: Provider, model: &str) -> Result<(), String> {
    valid_model(model)?;
    if role == Role::PhotosCreator {
        if provider != Provider::Codex {
            return Err("The Photos creator makes images with the Codex CLI: choose the codex provider.".into());
        }
    } else if provider == Provider::Codex {
        return Err("Codex is only for the Photos creator; choose claude or opencode for this role.".into());
    }
    Ok(())
}

/// A model id is passed as one argument; keep it to characters real ids use.
pub fn valid_model(model: &str) -> Result<(), String> {
    let ok_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '#' | '@' | '-');
    if model.is_empty() || model.chars().count() > MAX_MODEL_CHARS || !model.chars().all(ok_char) || model.starts_with('-') {
        return Err(format!(
            "A model id is 1-{MAX_MODEL_CHARS} characters of letters, digits and . _ : / # @ -, and does not start with a dash."
        ));
    }
    Ok(())
}

// --------------------------------------------------------------- request --

#[derive(Debug, Clone)]
pub struct Request {
    pub provider: Provider,
    pub model: String,
    pub prompt: String,
    /// A JSON Schema (object) the reply must follow.
    pub schema: Option<Value>,
    pub timeout: Duration,
}

impl Request {
    pub fn new(provider: Provider, model: &str, prompt: &str, schema: Option<Value>) -> Result<Self, String> {
        valid_model(model)?;
        if prompt.trim().is_empty() {
            return Err("The prompt is empty.".into());
        }
        if prompt.len() > MAX_PROMPT_BYTES {
            return Err(format!("The prompt is larger than {MAX_PROMPT_BYTES} bytes."));
        }
        Ok(Self { provider, model: model.to_owned(), prompt: prompt.to_owned(), schema, timeout: DEFAULT_TIMEOUT })
    }

    /// The program and arguments. The prompt is always the last argument, and
    /// never starts with a dash, so it cannot be read as a flag.
    pub fn argv(&self) -> Vec<String> {
        let prompt = if self.prompt.starts_with('-') { format!("Task:\n{}", self.prompt) } else { self.prompt.clone() };
        let mut argv: Vec<String> = match self.provider {
            Provider::Claude => {
                let mut a: Vec<String> =
                    ["claude", "-p", "--output-format", "json", "--tools", "", "--no-session-persistence", "--model"]
                        .map(String::from)
                        .into();
                a.push(self.model.clone());
                if let Some(schema) = &self.schema {
                    a.push("--json-schema".into());
                    a.push(schema.to_string());
                }
                a
            }
            Provider::Opencode => {
                let mut a: Vec<String> =
                    ["opencode", "run", "--format", "json", "--archived", "--agent", OPENCODE_AGENT, "-m"].map(String::from).into();
                a.push(self.model.clone());
                a
            }
            Provider::Codex => {
                let mut a: Vec<String> = [
                    "codex", "exec", "--json", "--skip-git-repo-check", "--ephemeral", "--ignore-user-config", "--ignore-rules", "-s", "read-only", "-m",
                ]
                .map(String::from)
                .into();
                a.push(self.model.clone());
                a
            }
        };
        let prompt = match (self.provider, &self.schema) {
            // opencode and codex have no schema flag: ask for it, then check the shape here.
            (Provider::Opencode | Provider::Codex, Some(schema)) => format!(
                "{prompt}\n\nReply with ONLY a JSON value, no prose and no code fence, that follows this JSON Schema:\n{schema}"
            ),
            _ => prompt,
        };
        argv.push(prompt);
        argv
    }
}

/// The opencode agent Pusher runs as. The owner's default agent may run shell
/// commands and edit files; a model call from Pusher must only answer.
pub const OPENCODE_AGENT: &str = "pusher-model";

/// `opencode.json` declaring [`OPENCODE_AGENT`] with every permission denied.
/// The runner writes it into the scratch directory each call runs in.
pub fn opencode_config() -> String {
    serde_json::json!({
        "$schema": "https://opencode.ai/config.json",
        "agent": { OPENCODE_AGENT: {
            "mode": "primary",
            "description": "Pusher model call: answers with JSON, uses no tools.",
            "prompt": "You answer only with the JSON the user asks for. You have no tools: never run commands, read or write files, or browse.",
            "permission": { "*": "deny" }
        }}
    })
    .to_string()
}

// ----------------------------------------------------------------- usage --

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// What the CLI reports; an estimate when the owner is on a subscription.
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub value: Value,
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// The CLI is not installed or could not start.
    Missing(String),
    /// It did not finish in time and was stopped.
    Timeout,
    /// It exited with an error or reported one.
    Failed(String),
    /// It answered, but not with usable JSON.
    NotJson(String),
    /// It answered JSON that does not follow the requested shape.
    WrongShape(String),
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelError::Missing(w) => write!(f, "The model CLI is not available: {w}"),
            ModelError::Timeout => write!(f, "The model did not answer in time and was stopped."),
            ModelError::Failed(w) => write!(f, "The model reported an error: {w}"),
            ModelError::NotJson(w) => write!(f, "The model did not return JSON: {w}"),
            ModelError::WrongShape(w) => write!(f, "The model's JSON has the wrong shape: {w}"),
        }
    }
}

fn clip(s: &str) -> String {
    s.chars().take(300).collect()
}

fn num(v: Option<&Value>) -> u64 {
    v.and_then(Value::as_u64).unwrap_or(0)
}

// ---------------------------------------------------------- JSON handling --

/// The JSON a model wrote in `text`: the whole text, a fenced block, or the
/// outermost `{...}` / `[...]`.
pub fn extract_json(text: &str) -> Option<Value> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Some(v);
    }
    if let Some(start) = t.find("```") {
        let rest = &t[start + 3..];
        let rest = rest.strip_prefix("json").or_else(|| rest.strip_prefix("JSON")).unwrap_or(rest);
        if let Some(end) = rest.find("```") {
            if let Ok(v) = serde_json::from_str::<Value>(rest[..end].trim()) {
                return Some(v);
            }
        }
    }
    for (open, close) in [('{', '}'), ('[', ']')] {
        if let (Some(a), Some(b)) = (t.find(open), t.rfind(close)) {
            if a < b {
                if let Ok(v) = serde_json::from_str::<Value>(&t[a..=b]) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// The subset of JSON Schema Pusher uses: `type`, `properties`, `required`,
/// `items`, `enum`, `minItems`, `maxItems`, `minLength`, `maxLength`.
/// Unknown keywords are ignored; a violation says where.
pub fn check_shape(value: &Value, schema: &Value) -> Result<(), String> {
    fn at(path: &str, msg: String) -> String {
        if path.is_empty() { msg } else { format!("{path}: {msg}") }
    }
    fn go(v: &Value, s: &Value, path: &str) -> Result<(), String> {
        if let Some(options) = s.get("enum").and_then(Value::as_array) {
            if !options.contains(v) {
                return Err(at(path, "is not one of the allowed values".into()));
            }
        }
        let kind = s.get("type").and_then(Value::as_str);
        let ok = match kind {
            Some("object") => v.is_object(),
            Some("array") => v.is_array(),
            Some("string") => v.is_string(),
            Some("boolean") => v.is_boolean(),
            Some("integer") => v.is_i64() || v.is_u64(),
            Some("number") => v.is_number(),
            Some("null") => v.is_null(),
            _ => true,
        };
        if !ok {
            return Err(at(path, format!("expected {}", kind.unwrap_or("a value"))));
        }
        if let (Some(text), true) = (v.as_str(), true) {
            let n = text.chars().count() as u64;
            if s.get("minLength").and_then(Value::as_u64).is_some_and(|m| n < m) {
                return Err(at(path, "is too short".into()));
            }
            if s.get("maxLength").and_then(Value::as_u64).is_some_and(|m| n > m) {
                return Err(at(path, "is too long".into()));
            }
        }
        if let Some(obj) = v.as_object() {
            for name in s.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                if !obj.contains_key(name) {
                    return Err(at(path, format!("is missing {name:?}")));
                }
            }
            if let Some(props) = s.get("properties").and_then(Value::as_object) {
                for (key, sub) in props {
                    if let Some(child) = obj.get(key) {
                        go(child, sub, &if path.is_empty() { key.clone() } else { format!("{path}.{key}") })?;
                    }
                }
            }
        }
        if let Some(items) = v.as_array() {
            let n = items.len() as u64;
            if s.get("minItems").and_then(Value::as_u64).is_some_and(|m| n < m) {
                return Err(at(path, "has too few items".into()));
            }
            if s.get("maxItems").and_then(Value::as_u64).is_some_and(|m| n > m) {
                return Err(at(path, "has too many items".into()));
            }
            if let Some(sub) = s.get("items") {
                for (i, item) in items.iter().enumerate() {
                    go(item, sub, &format!("{path}[{i}]"))?;
                }
            }
        }
        Ok(())
    }
    go(value, schema, "")
}

// ---------------------------------------------------------------- parsers --

/// `claude -p --output-format json`. Trust `subtype`/`is_error` and the
/// structured output, not `stop_reason`, which reads `tool_use` on success.
pub fn parse_claude(stdout: &str, schema: Option<&Value>) -> Result<Reply, ModelError> {
    let doc: Value = serde_json::from_str(stdout.trim()).map_err(|e| ModelError::NotJson(format!("claude's output is not JSON ({e})")))?;
    let subtype = doc.get("subtype").and_then(Value::as_str).unwrap_or("");
    if doc.get("is_error").and_then(Value::as_bool).unwrap_or(false) || (!subtype.is_empty() && subtype != "success") {
        let why = doc.get("result").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(if subtype.is_empty() { "unknown error" } else { subtype });
        return Err(ModelError::Failed(clip(why)));
    }
    let value = match doc.get("structured_output").filter(|v| !v.is_null()) {
        Some(v) => v.clone(),
        None => {
            let text = doc.get("result").and_then(Value::as_str).unwrap_or("");
            extract_json(text).ok_or_else(|| ModelError::NotJson(clip(text)))?
        }
    };
    if let Some(schema) = schema {
        check_shape(&value, schema).map_err(ModelError::WrongShape)?;
    }
    let mut usage = Usage { duration_ms: doc.get("duration_ms").and_then(Value::as_u64), cost_usd: doc.get("total_cost_usd").and_then(Value::as_f64), ..Usage::default() };
    // Per-model totals are the complete figure (they include every call).
    if let Some(models) = doc.get("modelUsage").and_then(Value::as_object) {
        for m in models.values() {
            usage.input_tokens += num(m.get("inputTokens"));
            usage.output_tokens += num(m.get("outputTokens"));
            usage.cache_read_tokens += num(m.get("cacheReadInputTokens"));
            usage.cache_write_tokens += num(m.get("cacheCreationInputTokens"));
        }
    } else if let Some(u) = doc.get("usage") {
        usage.input_tokens = num(u.get("input_tokens"));
        usage.output_tokens = num(u.get("output_tokens"));
        usage.cache_read_tokens = num(u.get("cache_read_input_tokens"));
        usage.cache_write_tokens = num(u.get("cache_creation_input_tokens"));
    }
    Ok(Reply { value, usage })
}

/// `opencode run --format json`: one JSON event per line. The reply is the
/// concatenated `text` parts; tokens and cost come from `step_finish`.
pub fn parse_opencode(stdout: &str, schema: Option<&Value>) -> Result<Reply, ModelError> {
    let mut text = String::new();
    let mut usage = Usage::default();
    let mut cost = 0.0_f64;
    let mut priced = false;
    let (mut first, mut last) = (None::<u64>, None::<u64>);
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
        if let Some(t) = event.get("timestamp").and_then(Value::as_u64) {
            first.get_or_insert(t);
            last = Some(t);
        }
        match event.get("type").and_then(Value::as_str) {
            Some("text") => text.push_str(event.pointer("/part/text").and_then(Value::as_str).unwrap_or("")),
            Some("error") => {
                let why = event.pointer("/error/data/message").or_else(|| event.pointer("/error/message")).and_then(Value::as_str).unwrap_or("opencode reported an error");
                return Err(ModelError::Failed(clip(why)));
            }
            Some("step_finish") => {
                let part = event.get("part");
                if let Some(c) = part.and_then(|p| p.get("cost")).and_then(Value::as_f64) {
                    cost += c;
                    priced = true;
                }
                if let Some(t) = part.and_then(|p| p.get("tokens")) {
                    usage.input_tokens += num(t.get("input"));
                    usage.output_tokens += num(t.get("output")) + num(t.get("reasoning"));
                    usage.cache_read_tokens += num(t.pointer("/cache/read"));
                    usage.cache_write_tokens += num(t.pointer("/cache/write"));
                }
            }
            _ => {}
        }
    }
    if text.trim().is_empty() {
        return Err(ModelError::NotJson("opencode returned no text".into()));
    }
    usage.cost_usd = priced.then_some(cost);
    usage.duration_ms = first.zip(last).map(|(a, b)| b.saturating_sub(a));
    let value = extract_json(&text).ok_or_else(|| ModelError::NotJson(clip(&text)))?;
    if let Some(schema) = schema {
        check_shape(&value, schema).map_err(ModelError::WrongShape)?;
    }
    Ok(Reply { value, usage })
}

/// `codex exec --json`: one JSON event per line. The reply is the
/// `agent_message` texts; tokens come from `turn.completed`. An `error` item
/// with severity `warning` (for example about the owner's global instructions)
/// is not fatal; any other error, or `turn.failed`, is.
pub fn parse_codex(stdout: &str, schema: Option<&Value>) -> Result<Reply, ModelError> {
    let mut texts: Vec<String> = Vec::new();
    let mut usage = Usage::default();
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
        match event.get("type").and_then(Value::as_str) {
            Some("item.completed") => {
                let item = event.get("item");
                match item.and_then(|i| i.get("type")).and_then(Value::as_str) {
                    Some("agent_message") => {
                        if let Some(t) = item.and_then(|i| i.get("text")).and_then(Value::as_str) {
                            texts.push(t.to_owned());
                        }
                    }
                    Some("error") => {
                        let severity = item.and_then(|i| i.get("severity")).and_then(Value::as_str).unwrap_or("");
                        if severity != "warning" {
                            let why = item.and_then(|i| i.get("message")).and_then(Value::as_str).unwrap_or("codex reported an error");
                            return Err(ModelError::Failed(clip(why)));
                        }
                    }
                    _ => {}
                }
            }
            Some("turn.failed") => {
                let why = event.pointer("/error/message").and_then(Value::as_str).unwrap_or("the turn failed");
                return Err(ModelError::Failed(clip(why)));
            }
            Some("error") => {
                let why = event.get("message").and_then(Value::as_str).unwrap_or("codex reported an error");
                return Err(ModelError::Failed(clip(why)));
            }
            Some("turn.completed") => {
                if let Some(u) = event.get("usage") {
                    usage.input_tokens += num(u.get("input_tokens"));
                    usage.output_tokens += num(u.get("output_tokens")) + num(u.get("reasoning_output_tokens"));
                    usage.cache_read_tokens += num(u.get("cached_input_tokens"));
                }
            }
            _ => {}
        }
    }
    let text = texts.join("\n");
    if text.trim().is_empty() {
        return Err(ModelError::NotJson("codex returned no text".into()));
    }
    let value = extract_json(&text).ok_or_else(|| ModelError::NotJson(clip(&text)))?;
    if let Some(schema) = schema {
        check_shape(&value, schema).map_err(ModelError::WrongShape)?;
    }
    Ok(Reply { value, usage })
}

pub fn parse(provider: Provider, stdout: &str, schema: Option<&Value>) -> Result<Reply, ModelError> {
    match provider {
        Provider::Claude => parse_claude(stdout, schema),
        Provider::Opencode => parse_opencode(stdout, schema),
        Provider::Codex => parse_codex(stdout, schema),
    }
}

/// Anything that can run a request. `pusherd` implements it with the CLIs;
/// tests implement it with a fake.
pub trait ModelRunner: Send + Sync {
    fn run(&self, request: &Request) -> Result<Reply, ModelError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLAUDE: &str = include_str!("../fixtures/claude-structured.json");
    const OPENCODE: &str = include_str!("../fixtures/opencode-run.jsonl");
    const CODEX: &str = include_str!("../fixtures/codex-exec.jsonl");

    fn schema() -> Value {
        json!({"type":"object","properties":{"ok":{"type":"boolean"},"word":{"type":"string"}},"required":["ok","word"]})
    }

    #[test]
    fn names_round_trip_and_unknown_ones_are_refused() {
        for p in Provider::ALL {
            assert_eq!(Provider::parse(p.as_str()), Some(p));
        }
        for r in Role::ALL {
            assert_eq!(Role::parse(r.as_str()), Some(r));
        }
        assert_eq!((Provider::parse("gpt"), Role::parse("x")), (None, None));
        assert!(Provider::Claude.enforces_schema() && !Provider::Opencode.enforces_schema());
    }

    #[test]
    fn model_ids_and_prompts_are_validated() {
        for ok in ["haiku", "claude-haiku-5-5", "opencode/deepseek-v4.1-flash-free", "moonshotai/kimi-k3.1-pro", "anthropic/claude:opus#high"] {
            assert!(valid_model(ok).is_ok(), "{ok}");
        }
        for bad in ["", "-m", "a b", "x;rm", "a\nb", &"m".repeat(101), "$(id)"] {
            assert!(valid_model(bad).is_err(), "{bad:?}");
        }
        assert!(Request::new(Provider::Claude, "haiku", "  ", None).is_err());
        assert!(Request::new(Provider::Claude, "haiku", &"x".repeat(MAX_PROMPT_BYTES + 1), None).is_err());
    }

    #[test]
    fn photos_creator_is_a_codex_role_and_existing_roles_are_unchanged() {
        assert_eq!(Role::parse("photos-creator"), Some(Role::PhotosCreator));
        assert_eq!(Role::PhotosCreator.label(), "Photos creator");
        let old: Vec<_> = Role::ALL[..3].iter().map(|r| (r.as_str(), r.label())).collect();
        assert_eq!(old, [("template_analyst", "Template analyst"), ("variant_writer", "Variant writer"), ("planner", "Planner")]);
        assert_eq!(Provider::ALL, [Provider::Claude, Provider::Opencode, Provider::Codex]);
        assert_eq!(Provider::parse("codex"), Some(Provider::Codex));
        assert_eq!(Provider::parse("openai"), None, "the old API provider is gone");
        assert!(!Provider::Codex.enforces_schema());
    }

    #[test]
    fn assignments_follow_the_role_rules() {
        assert!(valid_assignment(Role::PhotosCreator, Provider::Codex, "gpt-6.1-sol").is_ok());
        assert!(valid_assignment(Role::PhotosCreator, Provider::Codex, "-m").is_err());
        let openai_gone = valid_assignment(Role::PhotosCreator, Provider::Claude, "sonnet").unwrap_err();
        assert!(openai_gone.contains("codex provider"), "{openai_gone}");
        assert!(valid_assignment(Role::PhotosCreator, Provider::Opencode, "opencode/x").unwrap_err().contains("codex provider"));
        for role in [Role::TemplateAnalyst, Role::VariantWriter, Role::Planner] {
            let e = valid_assignment(role, Provider::Codex, "gpt-6.1-sol").unwrap_err();
            assert!(e.contains("only for the Photos creator") && e.contains("claude or opencode"), "{e}");
        }
        assert!(valid_assignment(Role::Planner, Provider::Claude, "sonnet").is_ok());
        assert!(valid_assignment(Role::VariantWriter, Provider::Opencode, "opencode/x").is_ok());
    }

    #[test]
    fn codex_argv_is_the_command_that_was_measured() {
        let a = Request::new(Provider::Codex, "gpt-6.1-sol", "Draw two cats.", None).unwrap().argv();
        assert_eq!(
            a,
            ["codex", "exec", "--json", "--skip-git-repo-check", "--ephemeral", "--ignore-user-config", "--ignore-rules", "-s", "read-only", "-m", "gpt-6.1-sol", "Draw two cats."]
        );
        let with_schema = Request::new(Provider::Codex, "m", "Make it.", Some(schema())).unwrap().argv();
        let prompt = with_schema.last().unwrap();
        assert!(prompt.starts_with("Make it.") && prompt.contains("ONLY a JSON value") && prompt.contains("\"required\""));
    }

    #[test]
    fn the_real_codex_events_parse_with_text_usage_and_a_warning_is_not_fatal() {
        let reply = parse_codex(CODEX, Some(&schema())).unwrap();
        assert_eq!(reply.value, json!({"ok": true, "word": "pusher"}));
        assert_eq!((reply.usage.input_tokens, reply.usage.output_tokens, reply.usage.cache_read_tokens), (66_000, 150, 40_000));
        assert_eq!(parse(Provider::Codex, CODEX, None).unwrap().value["word"], "pusher");
    }

    #[test]
    fn codex_failures_are_reported() {
        let item = |kind: &str, extra: &str| format!(r#"{{"type":"item.completed","item":{{"type":"{kind}"{extra}}}}}"#);
        let text = item("agent_message", r#","text":"{\"ok\":true,\"word\":\"a\"}""#);
        let hard = item("error", r#","message":"quota exceeded""#);
        assert!(matches!(parse_codex(&format!("{hard}\n{text}"), None), Err(ModelError::Failed(m)) if m == "quota exceeded"));
        let failed = r#"{"type":"turn.failed","error":{"message":"model not found"}}"#;
        assert!(matches!(parse_codex(&format!("{text}\n{failed}"), None), Err(ModelError::Failed(m)) if m == "model not found"));
        let warn = item("error", r#","message":"big","severity":"warning""#);
        assert!(parse_codex(&format!("{warn}\n{text}"), None).is_ok());
        assert!(matches!(parse_codex("", None), Err(ModelError::NotJson(_))));
        assert!(matches!(parse_codex(&item("agent_message", r#","text":"I cannot.""#), None), Err(ModelError::NotJson(_))));
        let wrong = item("agent_message", r#","text":"{\"ok\":1}""#);
        assert!(matches!(parse_codex(&wrong, Some(&schema())), Err(ModelError::WrongShape(_))));
        // Several messages join into one text.
        let two = format!("{}\n{}", item("agent_message", r#","text":"Here:""#), item("agent_message", r#","text":"{\"a\":1}""#));
        assert_eq!(parse_codex(&two, None).unwrap().value, json!({"a": 1}));
    }

    #[test]
    fn claude_argv_matches_the_command_that_was_measured() {
        let r = Request::new(Provider::Claude, "haiku", "Return ok.", Some(schema())).unwrap();
        let a = r.argv();
        assert_eq!(&a[..9], ["claude", "-p", "--output-format", "json", "--tools", "", "--no-session-persistence", "--model", "haiku"]);
        assert_eq!(a[9], "--json-schema");
        assert_eq!(serde_json::from_str::<Value>(&a[10]).unwrap(), schema());
        assert_eq!(a.last().unwrap(), "Return ok.");
        assert!(!Request::new(Provider::Claude, "haiku", "x", None).unwrap().argv().contains(&"--json-schema".into()));
    }

    #[test]
    fn opencode_argv_archives_the_session_and_asks_for_the_schema_in_the_prompt() {
        let r = Request::new(Provider::Opencode, "opencode/deepseek-v4.1-flash-free", "Make it.", Some(schema())).unwrap();
        let a = r.argv();
        assert_eq!(&a[..9], ["opencode", "run", "--format", "json", "--archived", "--agent", OPENCODE_AGENT, "-m", "opencode/deepseek-v4.1-flash-free"]);
        let prompt = a.last().unwrap();
        assert!(prompt.starts_with("Make it.") && prompt.contains("ONLY a JSON value") && prompt.contains("\"required\""));
    }

    #[test]
    fn a_prompt_cannot_be_read_as_a_flag() {
        for p in Provider::ALL {
            let a = Request::new(p, "m", "--dangerously-skip-permissions", None).unwrap().argv();
            assert!(a.last().unwrap().starts_with("Task:\n--dangerously"), "{p:?}");
        }
    }

    #[test]
    fn the_real_claude_output_parses_with_structure_usage_and_cost() {
        let reply = parse_claude(CLAUDE, Some(&schema())).unwrap();
        assert_eq!(reply.value, json!({"ok": true, "word": "pusher"}));
        assert_eq!(reply.usage.cost_usd, Some(0.0108542));
        assert_eq!(reply.usage.output_tokens, 93);
        assert_eq!(reply.usage.cache_write_tokens, 53_432);
        assert!(reply.usage.duration_ms.is_some());
    }

    #[test]
    fn claude_errors_and_wrong_shapes_are_reported_not_swallowed() {
        let err = |patch: Value| {
            let mut doc: Value = serde_json::from_str(CLAUDE).unwrap();
            for (k, v) in patch.as_object().unwrap() {
                doc[k] = v.clone();
            }
            parse_claude(&doc.to_string(), Some(&schema()))
        };
        assert!(matches!(err(json!({"is_error": true, "result": "rate limited"})), Err(ModelError::Failed(m)) if m == "rate limited"));
        assert!(matches!(err(json!({"subtype": "error_max_turns"})), Err(ModelError::Failed(_))));
        assert!(matches!(err(json!({"structured_output": {"ok": "yes", "word": "x"}})), Err(ModelError::WrongShape(m)) if m.contains("ok")));
        // No structured output: fall back to JSON in the text.
        assert_eq!(err(json!({"structured_output": null, "result": "```json\n{\"ok\":false,\"word\":\"a\"}\n```"})).unwrap().value, json!({"ok": false, "word": "a"}));
        assert!(matches!(err(json!({"structured_output": null, "result": "sorry"})), Err(ModelError::NotJson(_))));
        assert!(matches!(parse_claude("not json", None), Err(ModelError::NotJson(_))));
    }

    #[test]
    fn the_real_opencode_output_parses_with_tokens_and_duration() {
        let reply = parse_opencode(OPENCODE, Some(&schema())).unwrap();
        assert_eq!(reply.value, json!({"ok": true, "word": "pusher"}));
        assert_eq!((reply.usage.input_tokens, reply.usage.output_tokens, reply.usage.cache_read_tokens), (16_462, 12, 17_792));
        assert_eq!(reply.usage.cost_usd, Some(0.0));
        assert_eq!(reply.usage.duration_ms, Some(98));
    }

    #[test]
    fn opencode_failures_are_reported() {
        let error = r#"{"type":"error","timestamp":1,"error":{"data":{"message":"model not found"}}}"#;
        assert!(matches!(parse_opencode(error, None), Err(ModelError::Failed(m)) if m == "model not found"));
        assert!(matches!(parse_opencode("", None), Err(ModelError::NotJson(_))));
        let prose = r#"{"type":"text","timestamp":1,"part":{"text":"I cannot do that."}}"#;
        assert!(matches!(parse_opencode(prose, None), Err(ModelError::NotJson(_))));
        let wrong = r#"{"type":"text","timestamp":1,"part":{"text":"{\"ok\":1}"}}"#;
        assert!(matches!(parse_opencode(wrong, Some(&schema())), Err(ModelError::WrongShape(_))));
    }

    #[test]
    fn json_is_found_in_fences_and_surrounding_prose() {
        assert_eq!(extract_json("  {\"a\":1} "), Some(json!({"a": 1})));
        assert_eq!(extract_json("Here:\n```json\n[1,2]\n```\nDone"), Some(json!([1, 2])));
        assert_eq!(extract_json("Sure! {\"a\": {\"b\": 2}} hope it helps"), Some(json!({"a": {"b": 2}})));
        assert_eq!(extract_json("no json here"), None);
        assert_eq!(extract_json("{broken"), None);
    }

    #[test]
    fn the_shape_checker_covers_what_templates_need() {
        let s = json!({"type":"object","required":["items"],"properties":{"items":{"type":"array","minItems":1,"maxItems":2,"items":{"type":"object","required":["n"],"properties":{"n":{"type":"integer"},"kind":{"enum":["a","b"]},"t":{"type":"string","minLength":2,"maxLength":4}}}}}});
        assert!(check_shape(&json!({"items":[{"n":1,"kind":"a","t":"ab"}]}), &s).is_ok());
        for (bad, why) in [
            (json!({}), "items"),
            (json!({"items": []}), "too few"),
            (json!({"items": [{"n":1},{"n":2},{"n":3}]}), "too many"),
            (json!({"items": [{"n":"x"}]}), "items[0].n"),
            (json!({"items": [{"n":1.5}]}), "integer"),
            (json!({"items": [{"n":1,"kind":"z"}]}), "allowed"),
            (json!({"items": [{"n":1,"t":"a"}]}), "short"),
            (json!({"items": [{"n":1,"t":"abcde"}]}), "long"),
            (json!([]), "object"),
        ] {
            let e = check_shape(&bad, &s).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }
}
