//! State shared by the poll loop and the window commands.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use tauri::{AppHandle, Runtime};

use crate::commands::VolumePreview;
use crate::disk::format_bytes;
use crate::preview_scans::PreviewScans;
use crate::tasks::Stop;
use crate::tray::{self, TrayState};
use crate::windows;

use crate::env::ToolEnv;
use crate::runner::DataPaths;
use crate::tasks::SizeCache;
use crate::volume::UuidCache;

/// Everything the poll loop and the Settings/Preview commands both need.
/// Managed by Tauri as `Arc<Shared>`.
pub struct Shared {
    pub home: PathBuf,
    pub config_path: PathBuf,
    pub paths: DataPaths,
    pub sizes: Arc<SizeCache>,
    pub uuids: Arc<UuidCache>,
    /// Set once, shortly after launch: asking the login shell takes about a second.
    tools: OnceLock<Arc<ToolEnv>>,
    /// Cleanups in progress (auto mode and the Preview window can overlap
    /// briefly before the run lock refuses one). `cleaning_done` is signalled
    /// each time one ends, so a preview scan can wait for them.
    cleaning: Mutex<usize>,
    cleaning_done: Condvar,
    /// Whether the last check found any volume below its threshold.
    low: AtomicBool,
    /// Held across every read, edit and write of the config file from the
    /// window, so two quick edits (Ignore on two rows, or Ignore and Save)
    /// cannot both start from the old text and lose one of them.
    config_write: Mutex<()>,
    /// The latest preview scan of each volume, from a Scan in the Clean tab or
    /// from the estimate behind a notification. The Clean tab opens on it, so
    /// a notification's numbers have a list behind them. Memory only, so a
    /// clean from the CLI, which runs in another process, does not reach it;
    /// the Clean button re-checks every item, so that costs only stale numbers.
    previews: Mutex<PreviewStore>,
    /// The preview scan that the Clean tab and notifications share.
    pub scans: PreviewScans,
}

impl Shared {
    pub fn new(home: PathBuf, config_path: PathBuf) -> Self {
        Self {
            paths: DataPaths::beside(&config_path),
            home,
            config_path,
            sizes: Arc::new(SizeCache::default()),
            uuids: Arc::new(UuidCache::default()),
            tools: OnceLock::new(),
            cleaning: Mutex::new(0),
            cleaning_done: Condvar::new(),
            low: AtomicBool::new(false),
            config_write: Mutex::new(()),
            previews: Mutex::new(PreviewStore::default()),
            scans: PreviewScans::default(),
        }
    }

    /// Takes the config write lock. See `config_write`. A panic in another
    /// writer leaves the file as it was, so a poisoned lock is still usable.
    pub fn lock_config(&self) -> MutexGuard<'_, ()> {
        self.config_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Records the latest low/not-low reading and updates the menu bar icon.
    pub fn set_low<R: Runtime>(&self, app: &AppHandle<R>, low: bool) {
        self.low.store(low, Ordering::SeqCst);
        self.refresh_tray(app);
    }

    /// Marks a cleanup as running until the returned guard is dropped, which
    /// also happens if the cleanup panics, so the icon cannot stay stuck.
    /// An open window is told when the first cleanup starts.
    pub fn start_cleaning<R: Runtime>(self: &Arc<Self>, app: &AppHandle<R>) -> CleaningGuard<R> {
        if self.enter_cleaning() {
            tell_window_cleaning(app, true);
        }
        self.refresh_tray(app);
        CleaningGuard {
            shared: Arc::clone(self),
            app: app.clone(),
        }
    }

    /// Counts one more cleanup. True if none was running before.
    pub(crate) fn enter_cleaning(&self) -> bool {
        let mut count = self.lock_cleaning();
        *count += 1;
        *count == 1
    }

    /// Counts one cleanup as ended and wakes `wait_for_cleans`. True if none
    /// is left running.
    pub(crate) fn leave_cleaning(&self) -> bool {
        let mut count = self.lock_cleaning();
        *count = count.saturating_sub(1);
        self.cleaning_done.notify_all();
        *count == 0
    }

    /// True while any cleanup started with `start_cleaning` is running.
    pub fn is_cleaning(&self) -> bool {
        *self.lock_cleaning() > 0
    }

    /// Blocks until no cleanup is running. False if `stop` returned true
    /// first. `stop` is asked about every 200 ms, since nothing signals it.
    pub fn wait_for_cleans(&self, stop: Stop) -> bool {
        let mut count = self.lock_cleaning();
        while *count > 0 {
            if stop() {
                return false;
            }
            count = self
                .cleaning_done
                .wait_timeout(count, Duration::from_millis(200))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        !stop()
    }

    /// The count is a plain integer, so a panic elsewhere cannot leave it
    /// half-written and a poisoned lock is still usable.
    fn lock_cleaning(&self) -> MutexGuard<'_, usize> {
        self.cleaning.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn refresh_tray<R: Runtime>(&self, app: &AppHandle<R>) {
        let state = TrayState::from_flags(self.is_cleaning(), self.low.load(Ordering::SeqCst));
        tray::set_state(app, state);
    }

    /// The stored preview of every volume. See `previews`.
    pub fn previews(&self) -> Vec<VolumePreview> {
        self.lock_previews().list.clone()
    }

    /// Stores a scan of every mounted volume. See `PreviewStore::replace`.
    pub fn replace_previews(&self, fresh: Vec<VolumePreview>) {
        self.lock_previews().replace(fresh);
    }

    /// Stores a scan of one volume. See `PreviewStore::record`.
    pub fn record_preview(&self, fresh: VolumePreview) {
        self.lock_previews().record(fresh);
    }

    /// Drops the stored preview of the volume at `mount` after a clean there,
    /// and refuses any scan of it that started before now. Call it once the
    /// clean has finished.
    pub fn mark_cleaned(&self, mount: &str) {
        self.lock_previews().mark_cleaned(mount, Utc::now());
    }

    /// Drops `path`, and everything under it, from the stored scans. The rest
    /// of each scan stays, so unlike `mark_cleaned` no banner follows.
    pub fn forget_preview_path(&self, path: &Path) {
        self.lock_previews().forget_path(path);
    }

    /// A panic while holding the lock cannot leave the store half-written:
    /// each write is one `retain`, `insert` or swap of a finished list, so a
    /// poisoned lock is still usable.
    fn lock_previews(&self) -> MutexGuard<'_, PreviewStore> {
        self.previews.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The resolved tool PATH, or `None` while it is still being resolved.
    pub fn tools(&self) -> Option<Arc<ToolEnv>> {
        self.tools.get().cloned()
    }

    /// Records the resolved tool PATH. Later calls are ignored.
    pub fn set_tools(&self, env: ToolEnv) {
        if self.tools.set(Arc::new(env)).is_err() {
            log::warn!("tool PATH was already resolved; keeping the first result");
        }
    }
}

/// The latest preview scan of each volume, and when each was last cleaned.
/// See `Shared::previews`.
#[derive(Debug, Default)]
struct PreviewStore {
    list: Vec<VolumePreview>,
    /// When the last clean of each volume finished, keyed by mount.
    cleaned: HashMap<String, DateTime<Utc>>,
}

impl PreviewStore {
    /// False for a scan that started before the last clean of its volume
    /// finished, since it may list folders that clean removed. Scans and
    /// cleans run at the same time, so such a scan can finish afterwards.
    fn is_current(&self, fresh: &VolumePreview) -> bool {
        self.cleaned
            .get(&fresh.mount)
            .is_none_or(|&cleaned| fresh.scanned_at >= cleaned)
    }

    /// Puts `fresh` in place of the entry for the same mount. A stored entry
    /// from a scan that started later wins, because two scans can finish in
    /// either order.
    fn record(&mut self, fresh: VolumePreview) {
        if !self.is_current(&fresh) {
            return;
        }
        match self.list.iter_mut().find(|v| v.mount == fresh.mount) {
            Some(old) if old.scanned_at > fresh.scanned_at => {}
            Some(old) => *old = fresh,
            None => self.list.push(fresh),
        }
    }

    /// Puts `fresh`, a scan of every mounted volume, in place of the list. A
    /// volume missing from `fresh` is no longer mounted, so it is dropped.
    /// Stale scans and later stored entries are handled as in `record`.
    fn replace(&mut self, fresh: Vec<VolumePreview>) {
        let old = std::mem::take(&mut self.list);
        let kept: Vec<VolumePreview> = fresh
            .into_iter()
            .filter(|new| self.is_current(new))
            .map(|new| match old.iter().find(|o| o.mount == new.mount) {
                Some(o) if o.scanned_at > new.scanned_at => o.clone(),
                _ => new,
            })
            .collect();
        self.list = kept;
    }

    /// See `Shared::forget_preview_path`. Totals lose only what they counted,
    /// and protected items were never counted.
    fn forget_path(&mut self, gone: &Path) {
        let is_gone = |p: &str| Path::new(p).starts_with(gone);
        for volume in &mut self.list {
            let mut uncounted = 0;
            for task in &mut volume.tasks {
                task.notices.retain(|n| !is_gone(&n.path));
                task.items.retain(|i| {
                    let keep = !is_gone(&i.path);
                    if !keep && !i.ignored && !i.holds_ignored {
                        uncounted += i.bytes;
                    }
                    keep
                });
            }
            if uncounted > 0 {
                volume.total_bytes = volume.total_bytes.saturating_sub(uncounted);
                volume.total_text = format_bytes(volume.total_bytes);
            }
            volume.forecast.forget(gone);
        }
    }

    /// Drops the entry for `mount` and refuses its scans that started before `at`.
    fn mark_cleaned(&mut self, mount: &str, at: DateTime<Utc>) {
        self.list.retain(|v| v.mount != mount);
        self.cleaned.insert(mount.to_string(), at);
    }
}

/// Ends one "cleaning" mark when dropped. See `Shared::start_cleaning`.
pub struct CleaningGuard<R: Runtime> {
    shared: Arc<Shared>,
    app: AppHandle<R>,
}

impl<R: Runtime> Drop for CleaningGuard<R> {
    fn drop(&mut self) {
        if self.shared.leave_cleaning() {
            tell_window_cleaning(&self.app, false);
        }
        self.shared.refresh_tray(&self.app);
    }
}

/// Tells an open window whether a cleanup is running. A failure only leaves
/// the Clean tab's note out of date, so it is logged.
fn tell_window_cleaning<R: Runtime>(app: &AppHandle<R>, cleaning: bool) {
    if let Err(e) = windows::cleaning_changed(app, cleaning) {
        log::warn!("could not tell the window that cleaning changed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{PreviewItem, PreviewNotice, PreviewTask};
    use chrono::TimeZone;

    fn at(minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 22, 9, minute, 0).unwrap()
    }

    fn preview(mount: &str, minute: u32) -> VolumePreview {
        VolumePreview {
            name: mount.to_string(),
            mount: mount.to_string(),
            free_text: String::new(),
            tasks: Vec::new(),
            total_bytes: 0,
            total_text: String::new(),
            scanned_at: at(minute),
            forecast: Default::default(),
        }
    }

    fn store(list: Vec<VolumePreview>) -> PreviewStore {
        PreviewStore {
            list,
            cleaned: HashMap::new(),
        }
    }

    fn mounts_and_times(store: &PreviewStore) -> Vec<(&str, DateTime<Utc>)> {
        store
            .list
            .iter()
            .map(|v| (v.mount.as_str(), v.scanned_at))
            .collect()
    }

    #[test]
    fn forgetting_a_path_drops_it_and_what_is_under_it_and_nothing_else() {
        let item = |path: &str, bytes, ignored| PreviewItem {
            path: path.into(),
            bytes,
            size_text: String::new(),
            reason: String::new(),
            ignored,
            holds_ignored: false,
        };
        let notice = |path: &str| PreviewNotice {
            path: path.into(),
            size_text: String::new(),
            message: String::new(),
            deletable: true,
        };
        let mut volume = preview("/", 1);
        volume.total_bytes = 300;
        volume.tasks.push(PreviewTask {
            task: "git_worktrees".into(),
            items: vec![
                item("/w/stuck/node_modules", 100, false),
                item("/w/stuck/dist", 900, true),
                item("/w/stuck-two/node_modules", 200, false),
            ],
            error: None,
            notices: vec![notice("/w/stuck"), notice("/w/stuck-two")],
        });
        let mut s = store(vec![volume]);
        s.forget_path(Path::new("/w/stuck"));
        let kept = &s.list[0];
        let task = &kept.tasks[0];
        assert_eq!(task.items.len(), 1);
        assert_eq!(task.items[0].path, "/w/stuck-two/node_modules");
        assert_eq!(task.notices, vec![notice("/w/stuck-two")]);
        assert_eq!(kept.total_bytes, 200);
        assert!(s.cleaned.is_empty(), "this is not a clean");
    }

    #[test]
    fn forgetting_a_path_drops_it_from_the_forecast_and_counts_again() {
        use crate::runner::TaskScan;
        use crate::tasks::{Candidate, Estimate};
        use std::time::{Duration, SystemTime};
        let now = SystemTime::now();
        let cand = |path: &str, bytes, eligible_at| Candidate {
            path: path.into(),
            bytes,
            reason: String::new(),
            estimate: Estimate::Exact,
            eligible_at,
        };
        let soon = Some(now + Duration::from_secs(600));
        let scan = TaskScan {
            task: "git_worktrees",
            result: Ok(vec![
                cand("/w/stuck/node_modules", 100, soon),
                cand("/w/stuck-two/node_modules", 200, soon),
                cand("/w/stuck/cache", 0, None),
            ]),
            ignored: Default::default(),
            holds_ignored: Default::default(),
            notices: Vec::new(),
        };
        let mut volume = preview("/", 1);
        volume.forecast = crate::forecast::forecast_view(&[scan], now);
        let mut s = store(vec![volume]);
        s.forget_path(Path::new("/w/stuck"));
        let forecast = &s.list[0].forecast;
        let first = &forecast.windows[0];
        assert_eq!(first.items.len(), 1);
        assert_eq!(first.items[0].path, "/w/stuck-two/node_modules");
        assert_eq!((first.count, first.bytes), (1, 200));
        assert_eq!(forecast.windows[3].total_bytes, 200);
        assert!(forecast.every_run.is_empty());
    }

    #[test]
    fn a_volume_scan_replaces_only_its_own_volume() {
        let mut s = store(vec![preview("/", 1), preview("/Volumes/Work", 1)]);
        s.record(preview("/Volumes/Work", 5));
        assert_eq!(
            mounts_and_times(&s),
            vec![("/", at(1)), ("/Volumes/Work", at(5))]
        );
    }

    #[test]
    fn a_volume_scan_of_a_new_volume_is_added() {
        let mut s = store(vec![preview("/", 1)]);
        s.record(preview("/Volumes/Work", 5));
        assert_eq!(
            mounts_and_times(&s),
            vec![("/", at(1)), ("/Volumes/Work", at(5))]
        );
    }

    #[test]
    fn a_scan_that_started_earlier_does_not_replace_a_later_one() {
        let mut s = store(vec![preview("/", 5)]);
        s.record(preview("/", 1));
        assert_eq!(mounts_and_times(&s), vec![("/", at(5))]);
        s.replace(vec![preview("/", 1)]);
        assert_eq!(mounts_and_times(&s), vec![("/", at(5))]);
    }

    #[test]
    fn a_full_scan_drops_volumes_that_are_no_longer_mounted() {
        let mut s = store(vec![preview("/", 1), preview("/Volumes/Gone", 1)]);
        s.replace(vec![preview("/", 5)]);
        assert_eq!(mounts_and_times(&s), vec![("/", at(5))]);
    }

    #[test]
    fn a_clean_drops_its_volume_and_keeps_the_rest() {
        let mut s = store(vec![preview("/", 1), preview("/Volumes/Work", 1)]);
        s.mark_cleaned("/", at(3));
        assert_eq!(mounts_and_times(&s), vec![("/Volumes/Work", at(1))]);
    }

    #[test]
    fn a_scan_that_started_before_a_clean_finished_is_refused() {
        // A notification's estimate starts at :2, a clean of the same volume
        // finishes at :3, and the estimate lands after it.
        let mut s = store(Vec::new());
        s.mark_cleaned("/", at(3));
        s.record(preview("/", 2));
        assert!(s.list.is_empty(), "the late estimate must not come back");
        s.replace(vec![preview("/", 2), preview("/Volumes/Work", 2)]);
        assert_eq!(mounts_and_times(&s), vec![("/Volumes/Work", at(2))]);
    }

    #[test]
    fn a_scan_that_started_after_a_clean_is_kept() {
        let mut s = store(Vec::new());
        s.mark_cleaned("/", at(3));
        s.record(preview("/", 4));
        assert_eq!(mounts_and_times(&s), vec![("/", at(4))]);
    }

    #[test]
    fn waiting_for_cleans_returns_when_the_last_one_ends() {
        let shared = Arc::new(Shared::new(
            PathBuf::from("/u"),
            PathBuf::from("/u/config.toml"),
        ));
        assert!(shared.enter_cleaning());
        assert!(!shared.enter_cleaning(), "a second clean is not the first");
        let waiter = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || shared.wait_for_cleans(&|| false))
        };
        assert!(!shared.leave_cleaning(), "one clean is still running");
        std::thread::sleep(Duration::from_millis(50));
        assert!(!waiter.is_finished(), "must wait for the second clean too");
        assert!(shared.leave_cleaning());
        assert!(waiter.join().unwrap());
        assert!(!shared.is_cleaning());
    }

    #[test]
    fn waiting_for_cleans_gives_up_when_stopped() {
        let shared = Shared::new(PathBuf::from("/u"), PathBuf::from("/u/config.toml"));
        shared.enter_cleaning();
        assert!(!shared.wait_for_cleans(&|| true));
        assert!(shared.is_cleaning());
    }

    #[test]
    fn shared_previews_go_through_the_store() {
        let shared = Shared::new(PathBuf::from("/u"), PathBuf::from("/u/config.toml"));
        shared.replace_previews(vec![preview("/", 1), preview("/Volumes/Work", 1)]);
        shared.mark_cleaned("/");
        let left: Vec<String> = shared.previews().into_iter().map(|v| v.mount).collect();
        assert_eq!(left, vec!["/Volumes/Work".to_string()]);
        // Stamped with the real clock, so a scan from 2000 is stale.
        let mut old = preview("/", 1);
        old.scanned_at = Utc.with_ymd_and_hms(2000, 1, 1, 0, 0, 0).unwrap();
        shared.record_preview(old);
        assert_eq!(shared.previews().len(), 1);
    }
}
