//! A small history (at most one sample an hour, 90 days) to see trends a single look cannot:
//! a disk that will be full in three weeks, a battery that lost 5 % in two months.
//!
//! ~/.local/state/hestia/history.jsonl, one JSON object per line:
//!   {"t": 1795500000, "disks": {"/": [total, avail]}, "battery": 96.4}

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::checks::{self, human_bytes, Check, Status, Sys};

pub const EVERY: u64 = 3600; // at most one sample an hour
pub const KEEP: u64 = 90 * 86400;
/// Past KEEP, one battery reading a week stays for three years (without the disks),
/// so wear can be followed over months and years at a few kilobytes.
pub const LONG_KEEP: u64 = 3 * 365 * 86400;
pub const LONG_EVERY: u64 = 7 * 86400;
pub const WINDOW: u64 = 14 * 86400; // the trend looks at the last two weeks
pub const MIN_SPAN: u64 = 2 * 86400; // ... and needs at least two days of them
const STEADY: f64 = 50.0 * 1024.0 * 1024.0; // under 50 MiB a day a disk counts as steady

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Sample {
    pub t: u64,
    #[serde(default)]
    pub disks: BTreeMap<String, (u64, u64)>, // mount -> (total, avail)
    #[serde(default)]
    pub battery: Option<f64>,
}

pub fn sample(sys: &Sys, now: u64) -> Sample {
    let disks = checks::mounts(sys)
        .unwrap_or_default()
        .into_iter()
        .map(|m| (m.name, (m.total, m.avail)))
        .collect();
    Sample {
        t: now,
        disks,
        battery: checks::battery_health(sys).map(|h| (h * 10.0).round() / 10.0),
    }
}

/// Every readable sample, oldest first (a damaged line is skipped, not fatal).
pub fn load(path: &Path) -> Vec<Sample> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut v: Vec<Sample> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    v.sort_by_key(|s| s.t);
    v
}

/// Add `s` unless the last sample is younger than an hour; drop samples older than 90 days.
/// Returns the samples after the update.
pub fn record(path: &Path, s: Sample) -> std::io::Result<Vec<Sample>> {
    let mut all = load(path);
    if all.last().is_some_and(|last| s.t < last.t + EVERY) {
        return Ok(all);
    }
    if let Some(dir) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let old = all.iter().any(|x| {
        (!x.disks.is_empty() && x.t + KEEP + 86400 < s.t) || x.t + LONG_KEEP + 86400 < s.t
    });
    all.push(s);
    if old {
        // rewrite with the old samples thinned out (only once a day, not on every run)
        all = thin(std::mem::take(&mut all));
        let tmp = path.with_extension("tmp");
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        for x in &all {
            writeln!(f, "{}", serde_json::to_string(x).unwrap_or_default())?;
        }
        f.sync_all()?;
        fs::rename(tmp, path)?;
    } else {
        let mut f = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(path)?;
        writeln!(
            f,
            "{}",
            serde_json::to_string(all.last().unwrap()).unwrap_or_default()
        )?;
    }
    Ok(all)
}

/// The last 90 days as they are; before that one battery reading a week, for three years.
pub fn thin(all: Vec<Sample>) -> Vec<Sample> {
    let newest = all.last().map(|l| l.t).unwrap_or(0);
    let mut last_long: Option<u64> = None;
    let mut out = Vec::with_capacity(all.len());
    for mut x in all {
        if x.t + KEEP >= newest {
            out.push(x);
        } else if x.t + LONG_KEEP >= newest
            && x.battery.is_some()
            && last_long.is_none_or(|l| x.t >= l + LONG_EVERY)
        {
            last_long = Some(x.t);
            x.disks.clear();
            out.push(x);
        }
    }
    out
}

/// Least-squares slope of (t, y) in y per second.
fn slope(points: &[(f64, f64)]) -> Option<f64> {
    let n = points.len() as f64;
    if points.len() < 2 {
        return None;
    }
    let (mx, my) = (
        points.iter().map(|p| p.0).sum::<f64>() / n,
        points.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let (mut num, mut den) = (0.0, 0.0);
    for (x, y) in points {
        num += (x - mx) * (y - my);
        den += (x - mx) * (x - mx);
    }
    (den > 0.0).then_some(num / den)
}

/// "Disk trend": how fast each disk fills, and when the fastest would be full.
pub fn disk_trend(samples: &[Sample], now: u64) -> Check {
    let recent: Vec<&Sample> = samples.iter().filter(|s| s.t + WINDOW >= now).collect();
    let span = match (recent.first(), recent.last()) {
        (Some(a), Some(b)) => b.t.saturating_sub(a.t),
        _ => 0,
    };
    if span < MIN_SPAN {
        let days = span as f64 / 86400.0;
        return Check::new(
            "disk-trend",
            "Disk trend",
            Status::Unknown,
            format!("collecting history: {days:.1} of 2 days so far"),
        );
    }
    let last = recent.last().unwrap();
    let (mut worst, mut details, mut headline): (Status, Vec<String>, Option<(f64, String)>) =
        (Status::Ok, vec![], None);
    for (mount, (_, avail)) in &last.disks {
        let pts: Vec<(f64, f64)> = recent
            .iter()
            .filter_map(|s| {
                s.disks
                    .get(mount)
                    .map(|(total, avail)| (s.t as f64, total.saturating_sub(*avail) as f64))
            })
            .collect();
        let Some(per_sec) = slope(&pts) else { continue };
        let per_day = per_sec * 86400.0;
        if per_day < STEADY {
            details.push(format!("{mount}: steady"));
            continue;
        }
        let days_left = *avail as f64 / per_day;
        let st = if days_left < 7.0 {
            Status::Bad
        } else if days_left < 30.0 {
            Status::Warn
        } else {
            Status::Ok
        };
        worst = worst.max(st);
        details.push(format!(
            "{mount}: +{}/day, full in about {} days",
            human_bytes(per_day as u64),
            days_left.round()
        ));
        if headline.as_ref().is_none_or(|(d, _)| days_left < *d) {
            headline = Some((
                days_left,
                format!(
                    "{mount} fills in about {} days (+{}/day over the last {} days)",
                    days_left.round(),
                    human_bytes(per_day as u64),
                    span / 86400
                ),
            ));
        }
    }
    let summary = match (&headline, worst) {
        (Some((_, h)), Status::Warn | Status::Bad) => h.clone(),
        (Some((d, _)), _) => format!(
            "no disk will be full within a month (the fastest in about {} days)",
            d.round()
        ),
        (None, _) => format!("disks steady over the last {} days", span / 86400),
    };
    Check::new("disk-trend", "Disk trend", worst, summary).with(details)
}

/// Add "was 98% on 2026-09-25" to the battery check when the history goes back a month or more.
/// From half a year on, also the pace per year and when it would reach `warn_wear`% worn.
pub fn battery_note(checks: &mut [Check], samples: &[Sample], now: u64, warn_wear: f64) {
    let Some(old) = samples
        .iter()
        .find(|s| s.battery.is_some() && s.t + 30 * 86400 <= now)
    else {
        return;
    };
    let Some(now_h) = samples.iter().rev().find_map(|s| s.battery) else {
        return;
    };
    let then = old.battery.unwrap_or(now_h);
    if let Some(c) = checks.iter_mut().find(|c| c.id == "battery") {
        let days = (now - old.t) / 86400;
        c.details.push(format!(
            "{days} days ago it held {then:.0}%, now {now_h:.0}% ({:+.1} points)",
            now_h - then
        ));
        // From half a year on, the pace from all readings (a line through them, so one
        // odd reading does not swing it), and when it would reach the warning level.
        if days >= 180 {
            let points: Vec<(f64, f64)> = samples
                .iter()
                .filter_map(|s| s.battery.map(|b| (s.t as f64, b)))
                .collect();
            if let Some(per_sec) = slope(&points) {
                let per_year = per_sec * 365.0 * 86400.0;
                let mut line = format!("about {per_year:+.1} points a year");
                let warn_at = 100.0 - warn_wear;
                if per_year < -0.05 && now_h > warn_at {
                    let years = (now_h - warn_at) / -per_year;
                    if years < 1.0 {
                        line += &format!(
                            "; {warn_at:.0}% in about {:.0} months",
                            (years * 12.0).max(1.0)
                        );
                    } else {
                        line += &format!("; {warn_at:.0}% in about {years:.1} years");
                    }
                }
                c.details.push(line);
            }
        }
    }
}

/// Record a sample of this machine and add the trend checks (after "Disk errors").
pub fn apply(sys: &Sys, path: &Path, now: u64, wear_warn: f64, checks: &mut Vec<Check>) {
    let samples = record(path, sample(sys, now)).unwrap_or_else(|_| load(path));
    let at = checks
        .iter()
        .position(|c| c.id == "disk-errors")
        .map(|i| i + 1)
        .unwrap_or(checks.len());
    checks.insert(at, disk_trend(&samples, now));
    battery_note(checks, &samples, now, wear_warn);
}

/// The I/O error counts first seen in this boot, per disk (~/.local/state/hestia/disk-errors.json).
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ErrorBaseline {
    pub boot: String,
    pub counts: BTreeMap<String, u64>,
}

/// Judge "Disk errors" against this boot's first counts instead of the raw counter: a few errors
/// from plugging a disk in then warn once, while errors that come later keep warning until the
/// next boot. `save`: the timer's `hestia check` records the baseline; the web page only reads it.
pub fn apply_disk_errors(sys: &Sys, path: &Path, save: bool, checks: &mut [Check]) {
    let boot = checks::boot_id(sys);
    if boot.is_empty() {
        return;
    }
    let stored: ErrorBaseline = fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let known = (stored.boot == boot).then_some(stored.counts);
    if let Some(c) = checks.iter_mut().find(|c| c.id == "disk-errors") {
        *c = checks::disk_errors_since(sys, known.as_ref());
    }
    if !save {
        return;
    }
    let mut counts = known.clone().unwrap_or_default();
    for (name, _, n) in checks::io_error_counts(sys) {
        // a disk seen for the first time, or plugged in again (its counter started over)
        if counts.get(&name).is_none_or(|b| n < *b) {
            counts.insert(name, n);
        }
    }
    if known.as_ref() == Some(&counts) {
        return;
    }
    let text = serde_json::to_string(&ErrorBaseline { boot, counts }).unwrap_or_default();
    if let Some(dir) = path.parent() {
        let _ = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir);
    }
    let tmp = path.with_extension("tmp");
    let written = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|_| fs::rename(&tmp, path));
    if let Err(e) = written {
        eprintln!("hestia: cannot write {}: {e}", path.display());
    }
}
