use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) struct Slot {
    pub channel: String,
    pub title: String,
    pub date: String,
    pub time: String,
    pub confirmed_day: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pulse {
    pub uploaded_today: usize,
    pub waiting: usize,
    pub next: Option<usize>,
}

pub(crate) fn pulse(slots: Option<&[Slot]>, today: &str) -> Option<Pulse> {
    let slots = slots?;
    let mut summary = Pulse { uploaded_today: 0, waiting: 0, next: None };
    for (index, slot) in slots.iter().enumerate() {
        if let Some(day) = &slot.confirmed_day {
            summary.uploaded_today += usize::from(day == today);
        } else {
            summary.waiting += 1;
            if summary.next.is_none_or(|next: usize| slot.schedule_key() < slots[next].schedule_key()) {
                summary.next = Some(index);
            }
        }
    }
    Some(summary)
}

impl Slot {
    fn schedule_key(&self) -> (&str, &str) {
        (&self.date, &self.time)
    }

    pub(crate) fn new(channel: &str, title: &str, date: &str, time: &str) -> Result<Self, &'static str> {
        let (channel, title, date, time) = (channel.trim(), title.trim(), date.trim(), time.trim());
        let name = |s: &str, max| !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control);
        if !name(channel, 64) {
            return Err("Enter a channel name (1–64 characters).");
        }
        if !name(title, 120) {
            return Err("Enter a slot title (1–120 characters).");
        }
        if !valid_date(date) {
            return Err("Enter a valid calendar date (YYYY-MM-DD).");
        }
        if !valid_time(time) {
            return Err("Enter a local wall time (HH:MM, 00:00–23:59).");
        }
        Ok(Self { channel: channel.into(), title: title.into(), date: date.into(), time: time.into(), confirmed_day: None })
    }
}

fn number(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0, |acc, b| b.is_ascii_digit().then(|| acc * 10 + u32::from(*b - b'0')))
}

pub(crate) fn valid_date(date: &str) -> bool {
    let [y @ .., b'-', m0, m1, b'-', d0, d1] = date.as_bytes() else { return false; };
    if y.len() != 4 {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (number(y), number(&[*m0, *m1]), number(&[*d0, *d1])) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    year != 0 && (1..=days).contains(&day)
}

fn valid_time(time: &str) -> bool {
    let [h0, h1, b':', m0, m1] = time.as_bytes() else { return false; };
    number(&[*h0, *h1]).is_some_and(|h| h < 24) && number(&[*m0, *m1]).is_some_and(|m| m < 60)
}

pub(crate) struct Row<'a> {
    pub index: usize,
    pub slot: &'a Slot,
    pub lane: usize,
}

pub(crate) struct Lane {
    pub first: usize,
    pub last: usize,
}

pub(crate) fn timeline(slots: &[Slot]) -> (Vec<Lane>, Vec<Row<'_>>) {
    let mut chronological: Vec<_> = slots.iter().enumerate().collect();
    chronological.sort_by_key(|(_, slot)| slot.schedule_key());
    let mut channels = HashMap::new();
    let mut lanes = Vec::new();
    let rows = chronological.into_iter().enumerate().map(|(row, (index, slot))| {
        let lane = *channels.entry(slot.channel.as_str()).or_insert_with(|| {
            lanes.push(Lane { first: row, last: row });
            lanes.len() - 1
        });
        lanes[lane].last = row;
        Row { index, slot, lane }
    }).collect();
    (lanes, rows)
}

/// Distinguish an absent plan from all read errors. Do not follow symlinks or
/// open special files (including dangling links, which are not first use).
pub(crate) fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => fs::read(path).map(Some),
        Ok(_) => Err(io::Error::new(io::ErrorKind::InvalidData, "plan is not a regular file")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

struct Staging(Option<PathBuf>);

impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Same-directory staging doubles as a lock between app instances. Only a
/// writer that created the staging path may remove it. Refuse to overwrite a
/// changed snapshot; on first save install the complete file without clobbering
/// a destination that appeared after the check.
pub(crate) fn save(path: &Path, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing plan filename"))?;
    fs::create_dir_all(parent)?;
    let mut staging_name = std::ffi::OsString::from(".");
    staging_name.push(name);
    staging_name.push(".pending");
    let staging_path = parent.join(staging_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&staging_path).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::new(error.kind(), format!(
                "A save is pending or was interrupted at {}. Close all Pusher instances, move that pending file aside as a backup, then reopen Pusher.",
                staging_path.display(),
            ))
        } else {
            error
        }
    })?;
    let mut staging = Staging(Some(staging_path.clone()));
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    written?;
    if read(path)?.as_deref() != expected {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "plan changed on disk; reopen Pusher before saving"));
    }
    if expected.is_none() {
        fs::hard_link(&staging_path, path)?;
    } else {
        fs::rename(&staging_path, path)?;
        staging.0 = None;
    }
    Ok(())
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
