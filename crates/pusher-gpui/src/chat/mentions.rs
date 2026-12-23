//! `@` mentions in the chat draft: which token is being typed, what it suggests
//! (media ranked by name, connected accounts) and how a pick rewrites the draft.

use std::path::{Path, PathBuf};

/// How many suggestions the popup lists.
pub const MAX_SUGGESTIONS: usize = 8;

/// A connected account the owner can mention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: i64,
    pub handle: String,
    pub network: String,
}

/// The `@word` immediately before the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// Byte offset of the `@` in the draft.
    pub start: usize,
    /// The token with its `@`.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The `media/` entry: continues the token into the library.
    Folder,
    Media(PathBuf),
    Account(Account),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub pick: Pick,
    pub label: String,
    pub detail: String,
}

/// What the chat keeps about `@` mentions.
#[derive(Default)]
pub struct State {
    /// Highlighted row of the popup.
    pub selected: usize,
    /// The token the owner closed with Esc; it stays closed until the token changes.
    pub dismissed: Option<String>,
    /// Library files and connected accounts, read when a token opens.
    pub media: Vec<PathBuf>,
    pub accounts: Vec<Account>,
    /// The lists were requested for the token now being typed.
    pub fetched: bool,
}

pub fn active_token(input: &str) -> Option<Token> {
    let start = input.rfind(char::is_whitespace).map_or(0, |i| i + input[i..].chars().next().map_or(1, char::len_utf8));
    let word = &input[start..];
    word.starts_with('@').then(|| Token { start, text: word.to_owned() })
}

fn is_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '_' | '-' | '.' | '/')
}

fn tokens(text: &str) -> Vec<String> {
    text.split(is_separator).filter(|t| !t.is_empty()).map(str::to_lowercase).collect()
}

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut hay = hay.chars();
    needle.chars().all(|c| hay.any(|h| h == c))
}

/// True when `a` and `b` are at most one insertion, deletion or substitution apart.
fn within_one_edit(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let skip = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[skip..], &b[skip..]);
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Equal => a[1.min(a.len())..] == b[1.min(b.len())..],
        std::cmp::Ordering::Less => a == &b[1..],
        std::cmp::Ordering::Greater => &a[1..] == b,
    }
}

/// How well one query word matches one target word (0 = not at all).
fn word_score(q: &str, t: &str) -> u32 {
    if q == t {
        100
    } else if t.starts_with(q) {
        80
    } else if q.chars().count() >= 4 && within_one_edit(q, t) {
        70
    } else if q.chars().count() >= 2 && is_subsequence(q, t) {
        40
    } else {
        0
    }
}

/// Rank a library path (relative, `/`-separated) against a query: every query
/// word must match some word of the path; words of the file name count fully,
/// words of its folders ten points less. `None` when a word matches nothing.
pub fn rank(query: &str, target: &str) -> Option<u32> {
    let (folders, name) = target.rsplit_once('/').unwrap_or(("", target));
    let words: Vec<(String, u32)> = tokens(folders).into_iter().map(|t| (t, 10)).chain(tokens(name).into_iter().map(|t| (t, 0))).collect();
    let mut total = 0;
    for q in tokens(query) {
        let best = words.iter().map(|(t, penalty)| word_score(&q, t).saturating_sub(*penalty) * u32::from(word_score(&q, t) > 0)).max().unwrap_or(0);
        if best == 0 {
            return None;
        }
        total += best;
    }
    Some(total)
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Every query word is the start of a word in `fields`.
fn starts_all(query: &str, fields: &[&str]) -> bool {
    let words: Vec<String> = fields.iter().flat_map(|f| tokens(f.trim_start_matches('@'))).collect();
    tokens(query).iter().all(|q| words.iter().any(|w| w.starts_with(q.as_str())))
}

/// Direct search includes both accounts and files. The optional @media/
/// prefix scopes the result to files alone.
pub fn suggest(token: &str, library: &Path, media: &[PathBuf], accounts: &[Account]) -> Vec<Suggestion> {
    let query = token.strip_prefix('@').unwrap_or(token);
    if query.len() >= 6 && query.is_char_boundary(6) && query[..6].eq_ignore_ascii_case("media/") {
        let query = &query[6..];
        let mut hits: Vec<(u32, String, &PathBuf)> = media
            .iter()
            .filter_map(|p| {
                let rel = p.strip_prefix(library).unwrap_or(p).to_string_lossy().into_owned();
                rank(query, &rel).map(|score| (score, rel, p))
            })
            .collect();
        let plain = tokens(query).is_empty();
        hits.sort_by(|a, b| {
            let by_len = if plain { std::cmp::Ordering::Equal } else { a.1.len().cmp(&b.1.len()) };
            b.0.cmp(&a.0).then(by_len).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });
        return hits
            .into_iter()
            .take(MAX_SUGGESTIONS)
            .map(|(_, rel, p)| Suggestion {
                pick: Pick::Media(p.clone()),
                label: file_name(p),
                detail: rel.rsplit_once('/').map(|(dir, _)| dir.to_owned()).unwrap_or_default(),
            })
            .collect();
    }
    let mut out = Vec::new();
    if starts_all(query, &["media"]) {
        out.push(Suggestion { pick: Pick::Folder, label: "media/".into(), detail: "library".into() });
    }
    for a in accounts.iter().filter(|a| starts_all(query, &[&a.handle, &a.network])) {
        out.push(Suggestion { pick: Pick::Account(a.clone()), label: a.handle.clone(), detail: a.network.clone() });
    }
    if !media.is_empty() {
        let files = suggest(&format!("@media/{query}"), library, media, &[]);
        out.truncate(MAX_SUGGESTIONS - files.len().min(3));
        out.extend(files);
    }
    out.truncate(MAX_SUGGESTIONS);
    out
}

fn handle_text(a: &Account) -> String {
    if a.handle.starts_with('@') { a.handle.clone() } else { format!("@{}", a.handle) }
}

/// The text a pick puts in the draft in place of the token.
pub fn replacement(pick: &Pick) -> String {
    match pick {
        Pick::Folder => "@media/".into(),
        Pick::Media(p) => format!("@media/{} ", file_name(p)),
        Pick::Account(a) => format!("{} ", handle_text(a)),
    }
}

/// Replace just the active token, reusing an existing space to its right.
pub fn pick_edit(input: &str, token: &Token, pick: &Pick) -> (std::ops::Range<usize>, String) {
    let end = token.start + token.text.len();
    let replacement = replacement(pick);
    let consume_space = replacement.ends_with(' ') && input[end..].starts_with(' ');
    (token.start..end + usize::from(consume_space), replacement)
}

/// The chosen accounts whose `@handle` is still in the sent text, each once.
pub fn still_mentioned(text: &str, chosen: &[Account]) -> Vec<Account> {
    let mut out: Vec<Account> = Vec::new();
    for a in chosen {
        let handle = handle_text(a);
        let found = text.match_indices(&handle).any(|(i, _)| {
            text[i + handle.len()..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '_' | '-')))
        });
        if found && !out.iter().any(|o| o.id == a.id) {
            out.push(a.clone());
        }
    }
    out
}

#[cfg(test)]
#[path = "mentions_tests.rs"]
mod tests;
