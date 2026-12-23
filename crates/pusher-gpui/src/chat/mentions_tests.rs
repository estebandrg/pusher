use super::*;

fn acct(id: i64, handle: &str, network: &str) -> Account {
    Account { id, handle: handle.into(), network: network.into() }
}

fn lib() -> PathBuf {
    PathBuf::from("/w/media")
}

fn files(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|n| lib().join(n)).collect()
}

fn labels(s: &[Suggestion]) -> Vec<&str> {
    s.iter().map(|x| x.label.as_str()).collect()
}

#[test]
fn token_is_the_at_word_at_the_end_of_the_draft() {
    assert_eq!(active_token("@"), Some(Token { start: 0, text: "@".into() }));
    assert_eq!(active_token("hola @med"), Some(Token { start: 5, text: "@med".into() }));
    assert_eq!(active_token("a\n@media/neon st"), None, "a space ends the token");
    assert_eq!(active_token("@media/neon"), Some(Token { start: 0, text: "@media/neon".into() }));
    assert_eq!(active_token("mail a@b"), None, "an @ inside a word is not a mention");
    assert_eq!(active_token("hola @mine "), None, "the token is closed by a space");
    assert_eq!(active_token("hola"), None);
    assert_eq!(active_token(""), None);
    assert_eq!(active_token("x\n@m"), Some(Token { start: 2, text: "@m".into() }));
    assert_eq!(active_token("ñandú @ñu"), Some(Token { start: 8, text: "@ñu".into() }));
}

#[test]
fn ranking_prefers_exact_then_prefix_then_subsequence_and_tolerates_a_typo() {
    let exact = rank("neon", "neon.png").unwrap();
    let prefix = rank("neo", "neon.png").unwrap();
    let subseq = rank("nn", "neon.png").unwrap();
    assert!(exact > prefix && prefix > subseq, "{exact} {prefix} {subseq}");
    assert!(rank("neonn", "neon.png").is_some(), "one typo in a 5-letter word");
    assert!(rank("nexn", "neon.png").is_some(), "one substitution");
    assert!(rank("neo", "nxo.png").is_none() || rank("neo", "nxo.png").unwrap() < prefix, "short words get no typo tolerance");
    assert!(rank("xyz", "neon.png").is_none());
    assert!(rank("neon street", "neon_street-01.png").is_some(), "separators split tokens");
    assert!(rank("neon beach", "neon_street.png").is_none(), "every query word has to match");
    assert_eq!(rank("", "anything.png").is_some(), true, "an empty query matches everything");
    assert!(rank("NEON", "Neon.PNG").is_some(), "case is ignored");
    assert!(rank("promo", "promo/clip.mp4").unwrap() < rank("promo", "promo.mp4").unwrap(), "a folder match ranks below a file-name match");
}

#[test]
fn root_lists_media_folder_and_accounts_filtered_by_handle_or_network() {
    let accts = [acct(1, "@clips", "tiktok"), acct(2, "@canal", "youtube")];
    let all = suggest("@", &lib(), &[], &accts);
    assert_eq!(labels(&all), ["media/", "@clips", "@canal"]);
    assert_eq!(all[0].pick, Pick::Folder);
    assert_eq!(all[1].pick, Pick::Account(acct(1, "@clips", "tiktok")));
    assert_eq!(all[1].detail, "tiktok");
    assert_eq!(labels(&suggest("@cl", &lib(), &[], &accts)), ["@clips"]);
    assert_eq!(labels(&suggest("@YOUTUBE", &lib(), &[], &accts)), ["@canal"]);
    assert_eq!(labels(&suggest("@med", &lib(), &[], &accts)), ["media/"]);
    assert!(suggest("@zzz", &lib(), &[], &accts).is_empty());
}

#[test]
fn media_query_lists_closest_names_first_and_at_most_eight() {
    let m = files(&["sunset.mp4", "neon_street.png", "neon.png", "street-food.jpg", "promo/neon-logo.png", "beach.png"]);
    let got = suggest("@media/neon", &lib(), &m, &[acct(1, "@neon", "tiktok")]);
    assert_eq!(labels(&got), ["neon.png", "neon_street.png", "neon-logo.png"], "accounts are not listed after media/");
    assert_eq!(got[0].pick, Pick::Media(lib().join("neon.png")));
    assert_eq!(got[2].detail, "promo");
    assert_eq!(labels(&suggest("@media/stret", &lib(), &m, &[])), ["neon_street.png", "street-food.jpg"], "a typo still finds street");
    assert_eq!(labels(&suggest("@media/", &lib(), &files(&["b.png", "a.png"]), &[])), ["a.png", "b.png"], "no query: by name");
    let many: Vec<PathBuf> = (0..20).map(|i| lib().join(format!("clip{i:02}.mp4"))).collect();
    assert_eq!(suggest("@media/clip", &lib(), &many, &[]).len(), MAX_SUGGESTIONS);
    assert!(suggest("@media/nothing", &lib(), &m, &[]).is_empty());
}

fn apply(input: &str, token: &Token, pick: &Pick) -> String {
    let (range, replacement) = pick_edit(input, token, pick);
    let mut result = input.to_owned();
    result.replace_range(range, &replacement);
    result
}

#[test]
fn a_pick_replaces_the_token_in_the_draft() {
    let t = active_token("haz un video con @media/ne").unwrap();
    let media = Pick::Media(lib().join("neon street.png"));
    assert_eq!(replacement(&media), "@media/neon street.png ");
    assert_eq!(apply("haz un video con @media/ne", &t, &media), "haz un video con @media/neon street.png ");
    let t = active_token("sube a @cl").unwrap();
    let acc = Pick::Account(acct(1, "@clips", "tiktok"));
    assert_eq!(apply("sube a @cl", &t, &acc), "sube a @clips ");
    assert_eq!(replacement(&Pick::Account(acct(2, "canal", "youtube"))), "@canal ");
    let t = active_token("@me").unwrap();
    assert_eq!(apply("@me", &t, &Pick::Folder), "@media/", "the folder keeps the token open");
    assert_eq!(active_token("@media/").unwrap().text, "@media/");
}

#[test]
fn composer_pick_preserves_the_suffix_after_the_cursor() {
    let token = active_token("añadí @cl").unwrap();
    let account = Pick::Account(acct(1, "@clips", "tiktok"));
    assert_eq!(apply("añadí @cl ahora", &token, &account), "añadí @clips ahora");
    assert_eq!(apply("añadí @clahora", &token, &account), "añadí @clips ahora");
    assert_eq!(apply("añadí @cl ahora", &token, &Pick::Folder), "añadí @media/ ahora");
}

#[test]
fn only_accounts_still_in_the_text_are_sent() {
    let chosen = [acct(1, "@clips", "tiktok"), acct(2, "@canal", "youtube"), acct(1, "@clips", "tiktok")];
    assert_eq!(still_mentioned("sube a @clips ya", &chosen), vec![acct(1, "@clips", "tiktok")], "once, only the typed one");
    assert!(still_mentioned("sube a clips", &chosen).is_empty());
    assert!(still_mentioned("x @clipsmore", &chosen).is_empty(), "a longer word is another handle");
    assert_eq!(still_mentioned("@canal.", &chosen), vec![acct(2, "@canal", "youtube")]);
}

#[test]
fn direct_references_mix_accounts_and_files_without_a_path_prefix() {
    let files = files(&["hits/neon.wav", "photo.jpg"]);
    let accounts = [acct(2, "@neon", "youtube")];
    let all = suggest("@", &lib(), &files, &accounts);
    assert!(all.iter().any(|s| s.pick == Pick::Media(lib().join("hits/neon.wav"))));
    let matches = suggest("@neon", &lib(), &files, &accounts);
    assert_eq!(labels(&matches), ["@neon", "neon.wav"]);
    assert_eq!(matches[1].detail, "hits");
}
