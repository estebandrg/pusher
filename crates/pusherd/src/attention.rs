//! What needs the owner (`attention.list`), moving missed posts (`missed.plan` / `missed.apply`)
//! and `pusherd status`.

use crate::flow::Shared;
use crate::store::Store;
use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};
use std::path::Path;

pub(crate) fn list(_st: &Store, _ws: i64, _free: Option<u64>, _tz: &TimeZone, _now: i64) -> Result<Value, String> {
    Ok(json!({"items": []}))
}

pub(crate) fn plan(_st: &Store, _ws: i64, _tz: &TimeZone, _now: i64) -> Result<Value, String> {
    Ok(json!({"moves": []}))
}

pub(crate) fn command(_store: &Shared, _ws: i64, _name: &str, _o: &Map<String, Value>, _now: i64) -> Result<Value, String> {
    Err("unknown command".into())
}

pub(crate) fn status_text(_socket: &Path, _now: i64) -> Result<String, String> {
    Ok(String::new())
}

#[cfg(test)]
mod tests;
