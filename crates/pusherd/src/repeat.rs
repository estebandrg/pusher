//! The same video is not scheduled twice on one account: posting it again cannot be undone.
//!
//! "Same video" is the same variant (its slot's project is `…/projects/variant-<id>`) or the same
//! rendered output: the same file, or a file with identical bytes. A slot that was cancelled,
//! missed or failed never went out and blocks nothing.

use crate::store::Store;
use pusher_core::slots::SlotState;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

/// `output` is `None` while the video has no file of its own yet. `except` is the slot being moved.
pub(crate) fn refuse(st: &Store, account: i64, project_dir: &Path, output: Option<&Path>, except: Option<i64>) -> Result<(), String> {
    let variant = project_dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with("variant-"));
    for slot in st.list_slots().map_err(|e| e.to_string())? {
        let went_out = matches!(slot.state, SlotState::Published | SlotState::SentToInbox);
        let coming = matches!(slot.state, SlotState::Planned | SlotState::Creating | SlotState::Ready);
        if Some(slot.id) == except || !(went_out || coming) || st.account_for_slot(slot.id, &slot.account).ok().flatten().is_none_or(|a| a.id != account) {
            continue;
        }
        if !(variant && slot.project_dir == project_dir) && !output.is_some_and(|o| o == slot.output || identical(o, &slot.output)) {
            continue;
        }
        let when = jiff::Timestamp::from_second(slot.at).map_err(|e| e.to_string())?.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string();
        return Err(if went_out {
            format!("This video already went out on {} on {when}.", slot.account)
        } else {
            format!("This video is already scheduled on {} for {when}.", slot.account)
        });
    }
    Ok(())
}

fn identical(a: &Path, b: &Path) -> bool {
    let size = |p: &Path| std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len());
    let same = || -> std::io::Result<bool> {
        let (mut a, mut b) = (BufReader::new(File::open(a)?), BufReader::new(File::open(b)?));
        loop {
            let (left, right) = (a.fill_buf()?, b.fill_buf()?);
            let n = left.len().min(right.len());
            if n == 0 {
                return Ok(left.len() == right.len());
            }
            if left[..n] != right[..n] {
                return Ok(false);
            }
            a.consume(n);
            b.consume(n);
        }
    };
    size(a).is_some_and(|n| n > 0 && size(b) == Some(n)) && same().unwrap_or(false)
}
