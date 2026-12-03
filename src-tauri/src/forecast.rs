//! What becomes cleanable over the next week if nothing changes, for the
//! Upcoming tab.
//!
//! Every age rule compares a project's newest file time with the scan's
//! clock. So a scan with the clock moved forward by `HORIZON` finds what will
//! be stale by then, and each candidate's `eligible_at` says when it gets
//! there. `forecast_view` sorts those candidates into windows measured from
//! the real scan time. See `runner::forecast_volume` for the scan itself.

use std::path::Path;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::disk;
use crate::runner::TaskScan;
use crate::tasks::Candidate;

/// Where each window ends, in hours after the scan. Each window starts where
/// the one before it ends, and the first starts at the scan.
pub const WINDOW_HOURS: [u64; 4] = [1, 6, 24, 7 * 24];

/// How far ahead the forecast scan looks: the end of the last window.
pub const HORIZON: Duration = Duration::from_secs(WINDOW_HOURS[WINDOW_HOURS.len() - 1] * 3_600);

/// One candidate in the forecast. Mirrors `ForecastItem` in api.ts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForecastItem {
    pub task: String,
    pub path: String,
    pub bytes: u64,
    pub size_text: String,
    /// The task's reason, worded as at the end of the forecast. The Upcoming
    /// tab shows `eligible_at` instead, which reads correctly today.
    pub reason: String,
    /// When it becomes cleanable. `None` for items due on every run.
    pub eligible_at: Option<DateTime<Utc>>,
    /// In the config's `ignore` list, so no run removes it.
    pub ignored: bool,
    /// Holds a folder in the `ignore` list, so no run removes it either.
    pub holds_ignored: bool,
}

impl ForecastItem {
    fn protected(&self) -> bool {
        self.ignored || self.holds_ignored
    }
}

/// The items that become cleanable within one window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForecastWindow {
    /// The window ends this many hours after the scan.
    pub hours: u64,
    /// Every item, ignored ones included, soonest first.
    pub items: Vec<ForecastItem>,
    /// Items a run could remove. Ignored items are left out, as in `bytes`.
    pub count: usize,
    /// Bytes this window adds, leaving out ignored items like
    /// `TaskScan::cleanable_bytes` does.
    pub bytes: u64,
    pub bytes_text: String,
    /// Bytes from the scan to the end of this window, this one included.
    pub total_bytes: u64,
    pub total_text: String,
}

/// A task whose forecast scan failed. The forecast leaves its items out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForecastError {
    pub task: String,
    pub error: String,
}

/// One volume's forecast. Mirrors `Forecast` in api.ts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Forecast {
    /// One per `WINDOW_HOURS` entry, in order.
    pub windows: Vec<ForecastWindow>,
    /// Items with no age rule, such as tool caches and commands. Every run
    /// proposes them, so they belong to no window.
    pub every_run: Vec<ForecastItem>,
    pub errors: Vec<ForecastError>,
}

/// Sorts the candidates of a forecast scan into windows after `now`, the real
/// scan time. Items already eligible at `now` are left out, because the Clean
/// tab lists them. Pure, so the edges can be tested without a clock.
pub fn forecast_view(scans: &[TaskScan], now: SystemTime) -> Forecast {
    let mut forecast = Forecast {
        windows: WINDOW_HOURS.iter().map(|&hours| empty(hours)).collect(),
        ..Forecast::default()
    };
    for scan in scans {
        let candidates = match &scan.result {
            Ok(candidates) => candidates,
            Err(error) => {
                forecast.errors.push(ForecastError {
                    task: scan.task.to_string(),
                    error: error.clone(),
                });
                continue;
            }
        };
        for c in candidates {
            let item = item(scan, c);
            match c.eligible_at {
                None => forecast.every_run.push(item),
                Some(at) => {
                    if let Some(window) = window_of(at, now) {
                        forecast.windows[window].items.push(item);
                    }
                }
            }
        }
    }
    for window in &mut forecast.windows {
        window.items.sort_by_key(|i| i.eligible_at);
    }
    forecast.recount();
    forecast
}

impl Forecast {
    /// Sets each window's count, bytes and running total from its items,
    /// leaving out protected items.
    fn recount(&mut self) {
        let mut running = 0u64;
        for window in &mut self.windows {
            let open: Vec<&ForecastItem> = window.items.iter().filter(|i| !i.protected()).collect();
            window.count = open.len();
            window.bytes = open.iter().map(|i| i.bytes).sum();
            window.bytes_text = disk::format_bytes(window.bytes);
            running = running.saturating_add(window.bytes);
            window.total_bytes = running;
            window.total_text = disk::format_bytes(running);
        }
    }

    /// Drops `gone` and everything under it, for a folder sent to the Trash
    /// after the scan, and counts the windows again.
    pub fn forget(&mut self, gone: &Path) {
        let kept = |i: &ForecastItem| !Path::new(&i.path).starts_with(gone);
        for window in &mut self.windows {
            window.items.retain(kept);
        }
        self.every_run.retain(kept);
        self.recount();
    }
}

/// The index of the window `at` falls in, or `None` if it is at or before
/// `now` or beyond the last window. A window holds the times after its start
/// and up to and including its end.
fn window_of(at: SystemTime, now: SystemTime) -> Option<usize> {
    let ahead = at.duration_since(now).ok().filter(|d| !d.is_zero())?;
    WINDOW_HOURS
        .iter()
        .position(|&hours| ahead <= Duration::from_secs(hours * 3_600))
}

fn empty(hours: u64) -> ForecastWindow {
    ForecastWindow {
        hours,
        items: Vec::new(),
        count: 0,
        bytes: 0,
        bytes_text: disk::format_bytes(0),
        total_bytes: 0,
        total_text: disk::format_bytes(0),
    }
}

fn item(scan: &TaskScan, c: &Candidate) -> ForecastItem {
    ForecastItem {
        task: scan.task.to_string(),
        path: c.path.display().to_string(),
        bytes: c.bytes,
        size_text: c.size_text(),
        reason: c.reason.clone(),
        eligible_at: c.eligible_at.map(DateTime::<Utc>::from),
        ignored: scan.ignored.contains(&c.path),
        holds_ignored: scan.holds_ignored.contains(&c.path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::Estimate;
    use std::path::PathBuf;

    const HOUR: Duration = Duration::from_secs(3_600);

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    fn cand(path: &str, bytes: u64, eligible_at: Option<SystemTime>) -> Candidate {
        Candidate {
            path: PathBuf::from(path),
            bytes,
            reason: "untouched".into(),
            estimate: Estimate::Exact,
            eligible_at,
        }
    }

    fn scan(task: &'static str, cands: Vec<Candidate>) -> TaskScan {
        TaskScan {
            task,
            result: Ok(cands),
            ignored: Default::default(),
            holds_ignored: Default::default(),
            notices: Vec::new(),
        }
    }

    fn paths(window: &ForecastWindow) -> Vec<&str> {
        window.items.iter().map(|i| i.path.as_str()).collect()
    }

    #[test]
    fn the_horizon_is_the_end_of_the_last_window() {
        assert_eq!(HORIZON, 168 * HOUR);
    }

    #[test]
    fn each_edge_belongs_to_the_window_it_ends() {
        let n = now();
        let s = scan(
            "node_modules",
            vec![
                cand("/at-now", 1, Some(n)),
                cand("/1h", 2, Some(n + HOUR)),
                cand("/just-after-1h", 4, Some(n + HOUR + Duration::from_secs(1))),
                cand("/6h", 8, Some(n + 6 * HOUR)),
                cand("/24h", 16, Some(n + 24 * HOUR)),
                cand("/7d", 32, Some(n + 168 * HOUR)),
                cand("/beyond", 64, Some(n + 169 * HOUR)),
                cand("/first", 128, Some(n + Duration::from_secs(1))),
            ],
        );
        let f = forecast_view(&[s], n);
        let hours: Vec<u64> = f.windows.iter().map(|w| w.hours).collect();
        assert_eq!(hours, vec![1, 6, 24, 168]);
        assert_eq!(paths(&f.windows[0]), vec!["/first", "/1h"]);
        assert_eq!(paths(&f.windows[1]), vec!["/just-after-1h", "/6h"]);
        assert_eq!(paths(&f.windows[2]), vec!["/24h"]);
        assert_eq!(paths(&f.windows[3]), vec!["/7d"]);
    }

    #[test]
    fn windows_add_their_own_bytes_and_totals_run_from_the_scan() {
        let n = now();
        let s = scan(
            "node_modules",
            vec![
                cand("/a", 1_000, Some(n + HOUR / 2)),
                cand("/b", 2_000, Some(n + 3 * HOUR)),
                cand("/c", 4_000, Some(n + 3 * HOUR)),
                cand("/d", 8_000, Some(n + 100 * HOUR)),
            ],
        );
        let f = forecast_view(&[s], n);
        let bytes: Vec<u64> = f.windows.iter().map(|w| w.bytes).collect();
        let totals: Vec<u64> = f.windows.iter().map(|w| w.total_bytes).collect();
        let counts: Vec<usize> = f.windows.iter().map(|w| w.count).collect();
        assert_eq!(bytes, vec![1_000, 6_000, 0, 8_000]);
        assert_eq!(totals, vec![1_000, 7_000, 7_000, 15_000]);
        assert_eq!(counts, vec![1, 2, 0, 1]);
        assert_eq!(f.windows[1].bytes_text, disk::format_bytes(6_000));
        assert_eq!(f.windows[3].total_text, disk::format_bytes(15_000));
    }

    #[test]
    fn ignored_items_are_listed_but_never_counted() {
        let n = now();
        let mut s = scan(
            "git_worktrees",
            vec![
                cand("/kept", 5_000, Some(n + HOUR / 2)),
                cand("/holder", 7_000, Some(n + HOUR / 2)),
                cand("/open", 1_000, Some(n + HOUR / 2)),
            ],
        );
        s.ignored.insert(PathBuf::from("/kept"));
        s.holds_ignored.insert(PathBuf::from("/holder"));
        let f = forecast_view(&[s], n);
        let w = &f.windows[0];
        assert_eq!(w.items.len(), 3);
        assert_eq!((w.count, w.bytes, w.total_bytes), (1, 1_000, 1_000));
        let kept = w.items.iter().find(|i| i.path == "/kept").unwrap();
        assert!(kept.ignored);
        let holder = w.items.iter().find(|i| i.path == "/holder").unwrap();
        assert!(holder.holds_ignored);
    }

    #[test]
    fn items_with_no_age_are_kept_apart_and_already_due_ones_left_out() {
        let n = now();
        let s = scan(
            "cargo_clean",
            vec![
                cand("/every-run", 9_000, None),
                cand("/already", 3_000, Some(n - HOUR)),
            ],
        );
        let f = forecast_view(&[s], n);
        assert_eq!(f.every_run.len(), 1);
        assert_eq!(f.every_run[0].path, "/every-run");
        assert_eq!(f.every_run[0].eligible_at, None);
        assert!(f.windows.iter().all(|w| w.items.is_empty()));
        assert_eq!(f.windows[3].total_bytes, 0);
    }

    #[test]
    fn forgetting_a_folder_drops_it_and_what_is_under_it_and_counts_again() {
        let n = now();
        let s = scan(
            "git_worktrees",
            vec![
                cand("/w/stuck", 1_000, Some(n + HOUR / 2)),
                cand("/w/stuck/inner", 2_000, Some(n + 3 * HOUR)),
                cand("/w/stuckish", 4_000, Some(n + 3 * HOUR)),
                cand("/w/stuck/cache", 8_000, None),
            ],
        );
        let mut f = forecast_view(&[s], n);
        f.forget(Path::new("/w/stuck"));
        assert!(f.windows[0].items.is_empty());
        assert_eq!(paths(&f.windows[1]), vec!["/w/stuckish"]);
        assert!(f.every_run.is_empty());
        let totals: Vec<u64> = f.windows.iter().map(|w| w.total_bytes).collect();
        assert_eq!(totals, vec![0, 4_000, 4_000, 4_000]);
        assert_eq!(f.windows[0].count, 0);
    }

    #[test]
    fn a_failed_task_is_reported_and_others_still_count() {
        let n = now();
        let failed = TaskScan {
            result: Err("lsof broke".into()),
            ..scan("git_worktrees", vec![])
        };
        let ok = scan("node_modules", vec![cand("/a", 10, Some(n + HOUR))]);
        let f = forecast_view(&[failed, ok], n);
        assert_eq!(
            f.errors,
            vec![ForecastError {
                task: "git_worktrees".into(),
                error: "lsof broke".into(),
            }]
        );
        assert_eq!(f.windows[0].items[0].task, "node_modules");
        assert_eq!(
            f.windows[0].items[0].eligible_at,
            Some(DateTime::<Utc>::from(n + HOUR))
        );
    }
}
