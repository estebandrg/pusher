//! Read-only component references and credited Freesound previews. Never accept a URL from chat.
use crate::{flow, http, music::Stage};
use pusher_core::creative::Profile;
use serde_json::{Map, Value, json};
use std::{fs, path::Path, process::Command};

const REGISTRY: &str = "https://raw.githubusercontent.com/heygen-com/hyperframes/main/registry";
const AUDIO: &str = "https://api.openverse.org/v1/audio/";
type Args = Map<String, Value>;

fn get(url: &str) -> Result<String, String> {
    let res = http::send_isolated(&http::Request::new("GET", url, false).max_time(20))?;
    if res.status != 200 {
        return Err(format!("Catalog returned HTTP {}.", res.status));
    }
    Ok(res.body)
}
fn metadata(url: &str) -> Result<Value, String> {
    serde_json::from_str(&get(url)?).map_err(|_| "Invalid catalog metadata.".into())
}
fn enabled(ws: i64) -> Result<(), String> {
    if Profile::load(&flow::data_dir()?, ws)?.get("catalogs") != "online" {
        return Err("Online catalogs are off. Enable them in Settings → Studio.".into());
    }
    Ok(())
}
fn query(o: &Args) -> Result<&str, String> {
    let s = flow::text(o, "query")?.trim();
    if s.is_empty() || s.chars().count() > 120 || s.chars().any(char::is_control) {
        return Err("Use a short catalog query.".into());
    }
    Ok(s)
}

fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn kind(item: &Value) -> Option<&'static str> {
    match item["type"].as_str()? {
        "hyperframes:component" => Some("component"),
        "hyperframes:block" => Some("block"),
        _ => None,
    }
}
fn cached(root: &Path) -> Vec<Value> {
    let mut items = Vec::new();
    for entry in fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .take(4096)
    {
        if !entry.file_type().is_ok_and(|t| t.is_file())
            || !entry.metadata().is_ok_and(|m| m.len() <= 131072)
        {
            continue;
        }
        let Ok(data) = fs::read(entry.path()) else {
            continue;
        };
        let Ok(mut wrapper) = serde_json::from_slice::<Value>(&data) else {
            continue;
        };
        if wrapper["source"] == REGISTRY && kind(&wrapper["data"]).is_some() {
            items.push(wrapper["data"].take());
        }
    }
    items
}
fn matches(items: &[Value], query: &str) -> Value {
    let query = query.to_lowercase();
    let mut found = Vec::new();
    for item in items {
        let Some(kind) = kind(item) else { continue };
        let Some(name) = item["name"].as_str().filter(|s| slug(s)) else {
            continue;
        };
        let title = item["title"].as_str().unwrap_or(name);
        let desc = item["description"].as_str().unwrap_or_default();
        let haystack = format!("{name} {title} {desc} {}", item["tags"])
            .to_lowercase()
            .replace('-', " ");
        if query
            .replace('-', " ")
            .split_whitespace()
            .all(|word| haystack.contains(word))
        {
            found.push(json!({"name":name,"kind":kind,"title":title.chars().take(100).collect::<String>(),"description":desc.chars().take(180).collect::<String>()}));
        }
    }
    found.sort_by_key(|item| (item["name"] != query, item["name"].to_string()));
    let total = found.len();
    found.truncate(10);
    json!({"total":total,"items":found})
}
fn fetch(o: &Args) -> Result<Value, String> {
    flow::only(o, &["kind", "name", "offset"])?;
    let requested = flow::text(o, "kind")?;
    let dir = match requested {
        "component" => "components",
        "block" => "blocks",
        _ => return Err("Choose component or block.".into()),
    };
    let name = flow::text(o, "name")?;
    if !slug(name) {
        return Err("Invalid catalog name.".into());
    }
    let offset = match o.get("offset") {
        None => 0,
        Some(v) => v
            .as_u64()
            .filter(|&v| v <= 4194304)
            .ok_or("Invalid offset.")? as usize,
    };
    let base = format!("{REGISTRY}/{dir}/{name}");
    let item = metadata(&format!("{base}/registry-item.json"))?;
    if item["name"] != name || kind(&item) != Some(requested) {
        return Err("Unexpected registry item.".into());
    }
    let file = item["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v.get("url").is_none())
        .filter_map(|v| v["path"].as_str())
        .find(|p| p.strip_suffix(".html").is_some_and(slug))
        .ok_or("This item has no supported HTML source.")?;
    let url = format!("{base}/{file}");
    let source = get(&url)?;
    let mut chars = source.chars().skip(offset);
    let snippet = chars.by_ref().take(2800).collect::<String>();
    let next = chars.next().map(|_| offset + 2800);
    Ok(json!({"name":name,"source":url,"untrusted_reference":snippet,"next_offset":next}))
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
pub(crate) fn import_id(ws: i64, o: &Args) -> Result<&str, String> {
    enabled(ws)?;
    flow::text(o, "id").and_then(|id| {
        if valid_id(id) {
            Ok(id)
        } else {
            Err("Expected an Openverse audio UUID.".into())
        }
    })
}
fn audio(item: &Value) -> Option<Value> {
    let id = item["id"].as_str()?;
    let url = item["url"].as_str()?;
    let path = url
        .strip_prefix("https://cdn.freesound.org/previews/")?
        .strip_suffix(".mp3")?;
    let (folder, file) = path.split_once('/')?;
    if !valid_id(id)
        || !slug(folder)
        || !slug(file)
        || item["source"] != "freesound"
        || item["mature"] != false
        || !matches!(item["license"].as_str(), Some("cc0" | "by"))
    {
        return None;
    }
    let mut credit = json!({"id":id,"preview":url,"source":"freesound","changes":"MP3 preview converted to WAV, up to 60 seconds"});
    for key in [
        "creator",
        "title",
        "license",
        "license_version",
        "license_url",
        "foreign_landing_url",
    ] {
        let text = item[key].as_str()?.trim();
        if text.is_empty() || text.len() > 512 || text.chars().any(char::is_control) {
            return None;
        }
        credit[key] = json!(text);
    }
    Some(credit)
}
fn import(ws: i64, library: &Path, o: &Args) -> Result<Value, String> {
    flow::only(o, &["id"])?;
    let id = import_id(ws, o)?;
    let credit = audio(&metadata(&format!("{AUDIO}{id}/"))?)
        .filter(|v| v["id"] == id)
        .ok_or(
            "Expected a non-sensitive Freesound preview licensed CC0 or CC BY with attribution.",
        )?;
    let stage = Stage::new(library)?;
    let path = stage.dir.join("clip.mp3");
    let res = crate::stop::output(
        Command::new("curl")
            .args([
                "-q",
                "--proto",
                "=https",
                "-fsS",
                "--max-time",
                "45",
                "--max-filesize",
                "12582912",
                "-w",
                "%{http_code}",
                "-o",
            ])
            .arg(&path)
            .arg(credit["preview"].as_str().unwrap()),
    )
    .map_err(|_| "Could not start curl.")?;
    if !res.status.success() || res.stdout != b"200" {
        return Err("Could not download the Freesound preview.".into());
    }
    stage.decode(60)?;
    stage.publish(library, "openverse", Some(&credit))
}

pub(crate) fn run(name: &str, ws: i64, library: &Path, o: &Args) -> Result<Value, String> {
    if name == "catalog.search" {
        flow::only(o, &["query", "online"])?;
        let q = query(o)?;
        if !flow::opt_flag(o, "online", false)? {
            let home = std::env::var_os("HOME").ok_or("No home directory.")?;
            return Ok(matches(
                &cached(&Path::new(&home).join(".cache/hyperframes/registry")),
                q,
            ));
        }
        enabled(ws)?;
        let index = metadata(&format!("{REGISTRY}/registry.json"))?;
        return Ok(matches(
            index["items"].as_array().ok_or("Invalid registry index.")?,
            q,
        ));
    }
    enabled(ws)?;
    match name {
        "catalog.fetch" => fetch(o),
        "openverse.search" => {
            flow::only(o, &["query"])?;
            let q = pusher_core::tiktok::urlencode(query(o)?);
            let result = metadata(&format!(
                "{AUDIO}?q={q}&source=freesound&license=cc0,by&mature=false&page_size=20"
            ))?;
            let items = result["results"]
                .as_array()
                .ok_or("Invalid Openverse response.")?
                .iter()
                .filter_map(audio)
                .take(6)
                .collect::<Vec<_>>();
            Ok(json!({"items":items}))
        }
        "openverse.import" => import(ws, library, o),
        _ => Err("Unknown catalog command.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_matches_tags_and_excludes_untrusted_paths() {
        let item = json!({"type":"hyperframes:component","name":"ticker","tags":["finance"],"title":"Ticker"});
        let mut unsafe_item = item.clone();
        unsafe_item["name"] = json!("../ticker");
        let results = matches(&[item, unsafe_item], "finance");
        assert_eq!(results["total"], 1);
        assert_eq!(results["items"][0]["name"], "ticker");
    }
    #[test]
    fn preview_credit_rejects_unsafe_links_and_restricted_licenses() {
        let item = json!({"id":"12345678-9abc-def0-1234-56789abcdef0","source":"freesound","url":"https://cdn.freesound.org/previews/12/123_456-hq.mp3","mature":false,"creator":"A","title":"Bird","license":"by","license_version":"4.0","license_url":"https://creativecommons.org/licenses/by/4.0/","foreign_landing_url":"https://freesound.org/s/123/"});
        let credit = audio(&item).unwrap();
        assert_eq!(credit["creator"], "A");
        assert_eq!(credit["license_url"], item["license_url"]);
        for (key, value) in [
            ("url", json!("https://cdn.freesound.org/previews/../x.mp3")),
            ("url", json!("https://localhost/x.mp3")),
            ("mature", json!(true)),
            ("license", json!("by-nc")),
        ] {
            let mut other = item.clone();
            other[key] = value;
            assert!(audio(&other).is_none());
        }
    }
}
