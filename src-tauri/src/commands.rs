//! Commands the Settings and Preview windows call.
//!
//! These are thin: the work lives in `runner`, `settings` and `poll::scan`,
//! which are tested on their own. Blocking work runs on blocking threads.
//! Errors go back to the window as text, because that is what it shows.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;

use crate::about::{self, Link};
use crate::config::{self, Appearance, Config, Mode};
use crate::disk::{self, DiskSpace};
use crate::forecast::Forecast;
use crate::history::{self, Entry, Totals};
use crate::poll;
use crate::preview_scans::{self, Request, ScanPhase, Scope};
use crate::runner::{self, CleanRequest, LockBusy, RunLock, TaskScan, VolumeRun};
use crate::settings::{self, Settings};
use crate::state::Shared;
use crate::tasks::{self, Ctx, IgnoreList, KeptFolders, Protected};
use crate::updater::{self, UpdateStatus, Updates};
use crate::volume::Volume;
use crate::windows;

type SharedState<'a> = State<'a, Arc<Shared>>;

const STILL_STARTING: &str = "Picard is still starting up. Try again in a moment.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VolumeStatus {
    pub name: String,
    pub mount: String,
    pub free_text: String,
    /// Raw capacity, so the Clean tab can show disk size and free space.
    pub free_bytes: u64,
    pub total_bytes: u64,
    /// This volume's low-space threshold in bytes, so the Clean tab can show
    /// whether a clean would bring free space back above it.
    pub threshold_bytes: u64,
    pub low: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    pub mode: Mode,
    pub volumes: Vec<VolumeStatus>,
    /// "Projects: not mounted", one per unavailable root.
    pub unavailable: Vec<String>,
    /// A cleanup is running, from this window or in the background.
    pub cleaning: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreviewItem {
    pub path: String,
    pub bytes: u64,
    pub size_text: String,
    pub reason: String,
    /// In the config's `ignore` list: shown, but never removed.
    pub ignored: bool,
    /// Holds a folder in the `ignore` list, so it is never removed either.
    pub holds_ignored: bool,
}

/// See `tasks::Notice`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreviewNotice {
    pub path: String,
    pub size_text: String,
    pub message: String,
    /// Offers Delete, which moves the folder to the Trash.
    pub deletable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreviewTask {
    pub task: String,
    pub items: Vec<PreviewItem>,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<PreviewNotice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VolumePreview {
    pub name: String,
    pub mount: String,
    pub free_text: String,
    pub tasks: Vec<PreviewTask>,
    pub total_bytes: u64,
    pub total_text: String,
    /// When the scan of this volume started. A stored scan can be hours old.
    pub scanned_at: DateTime<Utc>,
    /// What becomes cleanable over the next week if nothing changes. For the
    /// Upcoming tab.
    pub forecast: Forecast,
}

/// Paths the user ticked on one volume.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Selection {
    pub mount: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunItem {
    pub task: String,
    pub path: String,
    pub size_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunFailure {
    pub task: String,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunResult {
    pub name: String,
    pub freed_text: String,
    pub removed: Vec<RunItem>,
    pub failed: Vec<RunFailure>,
    /// Left alone because the ignore list protects them; `reason` says why.
    pub skipped: Vec<RunFailure>,
    pub stopped: Option<String>,
    /// Set when the whole volume could not be cleaned, for example because
    /// another cleanup was already running.
    pub error: Option<String>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn load_config(shared: &Shared) -> Result<Config, String> {
    config::load(&shared.config_path, &shared.home).map_err(|e| format!("{e:#}"))
}

/// Runs blocking work off the async runtime.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| format!("background task failed: {e}"))?
}

#[tauri::command]
pub async fn get_status(state: SharedState<'_>) -> Result<Status, String> {
    let shared = Arc::clone(&state);
    blocking(move || {
        let config = load_config(&shared)?;
        let found = poll::scan(&config.roots, &shared.uuids);
        Ok(status_view(
            &config,
            &found.readings,
            &found.unavailable,
            shared.is_cleaning(),
        ))
    })
    .await
}

#[tauri::command]
pub async fn get_settings(state: SharedState<'_>) -> Result<Settings, String> {
    let shared = Arc::clone(&state);
    blocking(move || {
        let text = read_config_text(&shared)?;
        settings::read(&text, &shared.home).map_err(|e| format!("{e:#}"))
    })
    .await
}

/// The appearance the config asks for, so the window can match it on load.
#[tauri::command]
pub async fn get_appearance(state: SharedState<'_>) -> Result<Appearance, String> {
    let shared = Arc::clone(&state);
    blocking(move || load_config(&shared).map(|cfg| cfg.appearance)).await
}

#[tauri::command]
pub async fn save_settings<R: Runtime>(
    app: AppHandle<R>,
    state: SharedState<'_>,
    settings: Settings,
) -> Result<(), String> {
    let shared = Arc::clone(&state);
    let appearance = settings.appearance;
    blocking(move || {
        let _writing = shared.lock_config();
        let text = read_config_text(&shared)?;
        let updated =
            settings::apply(&text, &settings, &shared.home).map_err(|e| format!("{e:#}"))?;
        settings::write_private(&shared.config_path, &updated).map_err(|e| format!("{e:#}"))?;
        log::info!("settings saved to {}", shared.config_path.display());
        Ok(())
    })
    .await?;
    // The settings are saved by now, so a failure here only leaves the title
    // bar in the old appearance until the window next opens.
    if let Err(e) = windows::set_appearance(&app, appearance) {
        log::warn!("could not apply the appearance to the title bar: {e}");
    }
    Ok(())
}

/// The default `activity_ignore` names, for the Settings tab's Restore
/// defaults button.
#[tauri::command]
pub fn get_not_activity() -> Vec<String> {
    config::default_activity_ignore()
}

/// The `ignore` list as written in the config, for the Settings tab.
#[tauri::command]
pub async fn get_ignored(state: SharedState<'_>) -> Result<Vec<String>, String> {
    let shared = Arc::clone(&state);
    blocking(move || {
        let text = read_config_text(&shared)?;
        settings::ignored(&text, &shared.home).map_err(|e| format!("{e:#}"))
    })
    .await
}

/// Adds `path` to the `ignore` list, or takes it off. Ignoring only ever stops
/// removals, so any absolute path is accepted, not only current candidates.
#[tauri::command]
pub async fn set_ignored(
    state: SharedState<'_>,
    path: String,
    ignored: bool,
) -> Result<(), String> {
    let shared = Arc::clone(&state);
    blocking(move || {
        let _writing = shared.lock_config();
        let text = read_config_text(&shared)?;
        let updated = settings::set_ignored(&text, &path, ignored, &shared.home)
            .map_err(|e| format!("{e:#}"))?;
        if updated == text {
            return Ok(());
        }
        settings::write_private(&shared.config_path, &updated).map_err(|e| format!("{e:#}"))?;
        log::info!(
            "{} {path}",
            if ignored {
                "ignored"
            } else {
                "stopped ignoring"
            }
        );
        Ok(())
    })
    .await
}

/// How the current `ignore` list protects each of `paths`, in order:
/// "ignored", "holds_ignored", or null. Reads the config only, with no scan,
/// so the Clean tab can refresh every row after an Ignore or Unignore.
#[tauri::command]
pub async fn get_protection(
    state: SharedState<'_>,
    paths: Vec<String>,
) -> Result<Vec<Option<&'static str>>, String> {
    let shared = Arc::clone(&state);
    blocking(move || {
        let config = load_config(&shared)?;
        Ok(protection_view(&IgnoreList::new(&config.ignore), &paths))
    })
    .await
}

fn protection_view(ignore: &IgnoreList, paths: &[String]) -> Vec<Option<&'static str>> {
    paths
        .iter()
        .map(|p| match ignore.protects(std::path::Path::new(p)) {
            Some(Protected::Ignored) => Some("ignored"),
            Some(Protected::HoldsIgnored) => Some("holds_ignored"),
            None => None,
        })
        .collect()
}

/// Scans every volume through the shared preview scan, waiting first for any
/// running clean to end. `None` if the scan was cancelled; the page then keeps
/// the list it had. `ticket` comes back in the scan's phase, so the page can
/// tell its own scan from others. See `preview_scans`.
#[tauri::command]
pub async fn preview<R: Runtime>(
    app: AppHandle<R>,
    state: SharedState<'_>,
    ticket: Option<u64>,
) -> Result<Option<Vec<VolumePreview>>, String> {
    let shared = Arc::clone(&state);
    // Marked before any slow work, so a Cancel pressed straight after Scan counts.
    let mark = shared.scans.mark();
    blocking(move || {
        let config = load_config(&shared)?;
        let tools = shared.tools().ok_or(STILL_STARTING)?;
        let request = Request {
            scope: Scope::Every,
            mark,
            ticket,
        };
        preview_scans::scan(&shared, &config, &tools, request, &app)
    })
    .await
}

/// Where the shared preview scan is, so a window that opens mid-scan shows it.
#[tauri::command]
pub fn get_scan_state(state: SharedState<'_>) -> ScanPhase {
    state.scans.phase()
}

/// Cancels the running preview scan, whoever started it, and any waiting
/// their turn. Harmless when none runs.
#[tauri::command]
pub fn cancel_scan(state: SharedState<'_>) {
    log::info!("preview scan cancel asked for");
    state.scans.cancel();
}

/// The latest scan of each volume, from a Scan in the Clean tab or from the
/// estimate behind a notification. Empty when neither has run since launch.
#[tauri::command]
pub fn get_last_preview(state: SharedState<'_>) -> Vec<VolumePreview> {
    state.previews()
}

#[tauri::command]
pub async fn run_selected<R: Runtime>(
    app: AppHandle<R>,
    state: SharedState<'_>,
    selections: Vec<Selection>,
) -> Result<Vec<RunResult>, String> {
    let shared = Arc::clone(&state);
    blocking(move || {
        let _cleaning = shared.start_cleaning(&app);
        let config = load_config(&shared)?;
        let tools = shared.tools().ok_or(STILL_STARTING)?;
        let found = poll::scan(&config.roots, &shared.uuids);
        let mut out = Vec::new();
        for selection in selections {
            let Some((volume, _)) = found
                .readings
                .iter()
                .find(|(v, _)| v.mount.to_string_lossy() == selection.mount)
            else {
                return Err(format!("{} is no longer mounted", selection.mount));
            };
            let chosen: HashSet<PathBuf> = selection.paths.iter().map(PathBuf::from).collect();
            let result = runner::clean_volume(
                &config,
                volume,
                &shared.sizes,
                &shared.paths,
                &tools,
                CleanRequest::Selected(chosen),
                &runner::ignore_from_file(&shared.config_path, &shared.home),
            );
            // The stored scan may list what was just removed.
            if result.as_ref().is_ok_and(|r| !r.removed.is_empty()) {
                shared.mark_cleaned(&selection.mount);
            }
            out.push(run_view(&volume.name, result.map_err(|e| format!("{e:#}"))));
        }
        Ok(out)
    })
    .await
}

#[tauri::command]
pub async fn get_history(state: SharedState<'_>, limit: usize) -> Result<Vec<Entry>, String> {
    let shared = Arc::clone(&state);
    blocking(move || history::read_recent(&shared.paths.history, limit.min(500)).map_err(err)).await
}

/// Everything Picard has removed so far, summed from the history log.
#[tauri::command]
pub async fn get_totals(state: SharedState<'_>) -> Result<Totals, String> {
    let shared = Arc::clone(&state);
    blocking(move || history::read_totals(&shared.paths.history).map_err(err)).await
}

/// Whether Picard opens at login (a LaunchAgent written by the autostart plugin).
#[tauri::command]
pub fn get_launch_at_login<R: Runtime>(app: AppHandle<R>) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(err)
}

#[tauri::command]
pub fn set_launch_at_login<R: Runtime>(app: AppHandle<R>, enabled: bool) -> Result<(), String> {
    let launcher = app.autolaunch();
    let result = if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    };
    result.map_err(err)?;
    log::info!("launch at login {}", if enabled { "on" } else { "off" });
    Ok(())
}

/// Asks for a newer version. With automatic updates on, installs it too.
/// A failure comes back as `UpdateStatus::Failed`, not as an error, so the
/// About tab and the background task show it the same way.
#[tauri::command]
pub async fn check_for_update<R: Runtime>(
    app: AppHandle<R>,
    updates: State<'_, Arc<Updates>>,
    state: SharedState<'_>,
) -> Result<UpdateStatus, String> {
    let auto_install = updater::auto_install_enabled(&state).await;
    Ok(updates.check(&app, auto_install).await)
}

/// Installs the update that `check_for_update` offered.
#[tauri::command]
pub async fn install_update<R: Runtime>(
    app: AppHandle<R>,
    updates: State<'_, Arc<Updates>>,
) -> Result<UpdateStatus, String> {
    Ok(updates.install_offered(&app).await)
}

/// Restarts Picard into the version that was installed.
#[tauri::command]
pub fn restart_to_update<R: Runtime>(
    app: AppHandle<R>,
    updates: State<'_, Arc<Updates>>,
    state: SharedState<'_>,
) -> Result<(), String> {
    updates.restart(&app, &state)
}

/// Opens one of the About tab's fixed pages in the default browser.
#[tauri::command]
pub async fn open_link(link: Link) -> Result<(), String> {
    blocking(move || about::open(link)).await
}

/// Shows a notice's folder in Finder.
#[tauri::command]
pub async fn reveal_notice(state: SharedState<'_>, path: String) -> Result<(), String> {
    let shared = Arc::clone(&state);
    blocking(move || {
        let config = load_config(&shared)?;
        tasks::reveal_folder(Path::new(&path), &config.roots)
    })
    .await
}

/// Moves a broken worktree to the Trash, after judging it again.
#[tauri::command]
pub async fn delete_notice(state: SharedState<'_>, path: String) -> Result<(), String> {
    let shared = Arc::clone(&state);
    blocking(move || trash_notice(&shared, &path, tasks::move_to_trash)).await
}

/// Hands the folder at `path` to `trash` if it may go. It stays out of the
/// history and totals, because the space returns only when the Trash is
/// emptied, but the stored scan forgets it. The run lock keeps any clean,
/// including the CLI's, from starting meanwhile. The config is read after
/// taking it, so the ignore list is the current one.
fn trash_notice(
    shared: &Shared,
    path: &str,
    trash: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let refused = |why: String| format!("did not delete {path}: {why}");
    // A clean that lands in this window reports the lock as busy and tries later.
    let _run = RunLock::acquire(&shared.paths.lock).map_err(|e| {
        refused(match e.downcast_ref::<LockBusy>() {
            Some(_) => "Picard is busy, try again".to_string(),
            None => format!("{e:#}"),
        })
    })?;
    let target = Path::new(path);
    let config = load_config(shared).map_err(refused)?;
    let found = poll::scan(&config.roots, &shared.uuids);
    let volumes = found.readings.iter().map(|(v, _)| v);
    let volume = tasks::volume_holding(target, volumes).map_err(refused)?;
    let exclude = tasks::build_exclude(&config.exclude).map_err(|e| refused(format!("{e:#}")))?;
    let ctx = Ctx::for_volume(volume, &exclude, SystemTime::now(), &shared.sizes);
    ctx.set_keep(IgnoreList::new(&config.ignore));
    let kept = KeptFolders {
        roots: &config.roots,
        home: &shared.home,
    };
    let canon = tasks::trash_broken_worktree(target, &ctx, shared.is_cleaning(), &kept, trash)?;
    shared.forget_preview_path(&canon);
    Ok(())
}

/// Shows the macOS folder picker as a sheet on the calling window. Returns the
/// chosen folder as it should appear in `roots` (`~/…` inside the home
/// folder), or `None` if the user cancelled.
#[tauri::command]
pub async fn pick_folder<R: Runtime>(
    window: WebviewWindow<R>,
    state: SharedState<'_>,
) -> Result<Option<String>, String> {
    let home = state.home.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Choose a folder for Picard to clean")
        .set_directory(&home)
        .pick_folder(move |picked| {
            // The receiver only goes away if the window closed meanwhile.
            let _ = tx.send(picked);
        });
    let Some(picked) = rx
        .await
        .map_err(|_| "the folder picker closed unexpectedly")?
    else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(err)?;
    Ok(Some(settings::display_root(&path, &home)))
}

/// Reads the config file through the same privacy check `config::load` uses.
fn read_config_text(shared: &Shared) -> Result<String, String> {
    use std::io::Read;
    let mut file = config::open_private(&shared.config_path)
        .map_err(|why| format!("not using {}: {why}", shared.config_path.display()))?;
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(err)?;
    Ok(text)
}

fn status_view(
    config: &Config,
    readings: &[(Volume, DiskSpace)],
    unavailable: &[crate::volume::UnavailableRoot],
    cleaning: bool,
) -> Status {
    Status {
        mode: config.mode,
        volumes: readings
            .iter()
            .map(|(v, space)| VolumeStatus {
                name: v.name.clone(),
                mount: v.mount.display().to_string(),
                free_text: disk::format_free(*space),
                free_bytes: space.free_bytes,
                total_bytes: space.total_bytes,
                threshold_bytes: config
                    .threshold_for(&v.mount, v.uuid.as_deref())
                    .bytes(space.total_bytes),
                low: crate::monitor::is_low(config, v, *space),
            })
            .collect(),
        unavailable: unavailable
            .iter()
            .map(|u| format!("{}: {}", u.name, u.reason))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        cleaning,
    }
}

/// The Clean tab's view of one volume's preview scan, which started at
/// `scanned_at`, with the Upcoming tab's `forecast` for the same volume.
pub(crate) fn preview_view(
    volume: &Volume,
    space: DiskSpace,
    scans: &[TaskScan],
    forecast: Forecast,
    scanned_at: DateTime<Utc>,
) -> VolumePreview {
    let tasks: Vec<PreviewTask> = scans
        .iter()
        .map(|s| {
            let notices = s
                .notices
                .iter()
                .map(|n| PreviewNotice {
                    path: n.path.display().to_string(),
                    size_text: disk::format_bytes(n.bytes),
                    message: n.message.clone(),
                    deletable: n.deletable,
                })
                .collect();
            match &s.result {
                Ok(cands) => PreviewTask {
                    task: s.task.to_string(),
                    items: cands
                        .iter()
                        .map(|c| PreviewItem {
                            path: c.path.display().to_string(),
                            bytes: c.bytes,
                            size_text: c.size_text(),
                            reason: c.reason.clone(),
                            ignored: s.ignored.contains(&c.path),
                            holds_ignored: s.holds_ignored.contains(&c.path),
                        })
                        .collect(),
                    error: None,
                    notices,
                },
                Err(e) => PreviewTask {
                    task: s.task.to_string(),
                    items: Vec::new(),
                    error: Some(e.clone()),
                    notices,
                },
            }
        })
        .collect();
    let total_bytes = scans.iter().map(TaskScan::cleanable_bytes).sum();
    VolumePreview {
        name: volume.name.clone(),
        mount: volume.mount.display().to_string(),
        free_text: disk::format_free(space),
        tasks,
        total_bytes,
        total_text: disk::format_bytes(total_bytes),
        scanned_at,
        forecast,
    }
}

fn run_view(name: &str, result: Result<VolumeRun, String>) -> RunResult {
    match result {
        Ok(run) => RunResult {
            name: name.to_string(),
            freed_text: disk::format_bytes(run.freed_bytes()),
            removed: run
                .removed
                .iter()
                .map(|(task, r)| RunItem {
                    task: task.to_string(),
                    path: r.path.display().to_string(),
                    size_text: disk::format_bytes(r.bytes),
                })
                .collect(),
            failed: run
                .failed
                .iter()
                .map(|(task, path, why)| RunFailure {
                    task: task.to_string(),
                    path: path.display().to_string(),
                    reason: why.clone(),
                })
                .collect(),
            skipped: run
                .skipped
                .iter()
                .map(|(task, path, why)| RunFailure {
                    task: task.to_string(),
                    path: path.display().to_string(),
                    reason: why.to_string(),
                })
                .collect(),
            stopped: run.stopped,
            error: None,
        },
        Err(e) => RunResult {
            name: name.to_string(),
            freed_text: disk::format_bytes(0),
            removed: Vec::new(),
            failed: Vec::new(),
            skipped: Vec::new(),
            stopped: None,
            error: Some(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{Candidate, Estimate, Notice, Removed};
    use std::cell::Cell;
    use std::fs;

    /// A `Shared` with a good config, and a broken worktree in its root.
    struct DeleteFixture {
        _dir: tempfile::TempDir,
        shared: Shared,
        worktree: PathBuf,
    }

    impl DeleteFixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().canonicalize().unwrap();
            let root = base.join("root");
            let worktree = root.join("stuck");
            fs::create_dir_all(&worktree).unwrap();
            let git = format!("gitdir: {}/repo/.git/worktrees/stuck\n", root.display());
            fs::write(worktree.join(".git"), git).unwrap();
            let config_path = base.join("config.toml");
            let config = format!("min_free_gb = 10\nroots = [\"{}\"]\n", root.display());
            fs::write(&config_path, config).unwrap();
            let shared = Shared::new(base.join("home"), config_path);
            Self {
                _dir: dir,
                shared,
                worktree,
            }
        }

        /// Runs `trash_notice` with a fake trash. Returns its result and
        /// whether the fake ran.
        fn delete(&self) -> (Result<(), String>, bool) {
            let called = Cell::new(false);
            let result = trash_notice(&self.shared, self.path(), |_| {
                called.set(true);
                Ok(())
            });
            (result, called.get())
        }

        fn path(&self) -> &str {
            self.worktree.to_str().unwrap()
        }
    }

    #[test]
    fn a_delete_passes_every_check_and_reaches_the_trash() {
        let fx = DeleteFixture::new();
        let (result, called) = fx.delete();
        assert_eq!(result, Ok(()));
        assert!(called);
    }

    #[test]
    fn a_delete_takes_the_lock_before_it_reads_the_config() {
        let fx = DeleteFixture::new();
        fs::write(&fx.shared.config_path, "not toml [").unwrap();
        let held = RunLock::acquire(&fx.shared.paths.lock).unwrap();
        let (result, called) = fx.delete();
        assert!(result.unwrap_err().contains("Picard is busy, try again"));
        assert!(!called);
        drop(held);
        let (result, called) = fx.delete();
        let err = result.unwrap_err();
        assert!(
            err.starts_with(&format!("did not delete {}", fx.path())),
            "{err}"
        );
        assert!(!called);
    }

    #[test]
    fn a_delete_is_refused_while_a_clean_is_marked_as_running() {
        let fx = DeleteFixture::new();
        fx.shared.enter_cleaning();
        let (result, called) = fx.delete();
        assert!(result.unwrap_err().contains("a cleanup is running"));
        assert!(!called);
    }

    #[test]
    fn a_failed_trash_leaves_the_stored_scan_alone() {
        let fx = DeleteFixture::new();
        fx.shared.record_preview(stored_notice(fx.path()));
        let result = trash_notice(&fx.shared, fx.path(), |_| Err("no".to_string()));
        assert!(result.is_err());
        assert_eq!(stored_notice_count(&fx.shared), 1);
    }

    #[test]
    fn a_delete_drops_the_row_from_the_stored_scan() {
        let fx = DeleteFixture::new();
        fx.shared.record_preview(stored_notice(fx.path()));
        fx.delete().0.unwrap();
        assert_eq!(stored_notice_count(&fx.shared), 0);
        assert_eq!(fx.shared.previews().len(), 1, "the volume stays listed");
    }

    fn stored_notice(path: &str) -> VolumePreview {
        VolumePreview {
            name: "test".into(),
            mount: "/".into(),
            free_text: String::new(),
            tasks: vec![PreviewTask {
                task: "git_worktrees".into(),
                items: Vec::new(),
                error: None,
                notices: vec![PreviewNotice {
                    path: path.into(),
                    size_text: "1 B".into(),
                    message: "broken".into(),
                    deletable: true,
                }],
            }],
            total_bytes: 0,
            total_text: String::new(),
            scanned_at: Utc::now(),
            forecast: Forecast::default(),
        }
    }

    fn stored_notice_count(shared: &Shared) -> usize {
        shared.previews()[0].tasks[0].notices.len()
    }

    #[test]
    fn not_activity_lists_the_default_names() {
        let names = get_not_activity();
        assert_eq!(names, config::default_activity_ignore());
        assert!(names.contains(&"AGENTS.md".to_string()));
        assert!(names.contains(&".claude".to_string()));
    }

    fn volume() -> Volume {
        Volume {
            dev: 1,
            mount: PathBuf::from("/System/Volumes/Data"),
            name: "Startup disk".into(),
            roots: vec![],
            uuid: None,
        }
    }

    const SPACE: DiskSpace = DiskSpace {
        free_bytes: 20_000_000_000,
        total_bytes: 994_000_000_000,
    };

    #[test]
    fn preview_shows_notices_even_when_the_scan_failed_and_never_counts_them() {
        let notice = Notice {
            path: PathBuf::from("/w/stuck"),
            bytes: 3_000_000_000,
            message: "broken".into(),
            deletable: true,
        };
        let scan = |result| TaskScan {
            task: "git_worktrees",
            result,
            ignored: Default::default(),
            holds_ignored: Default::default(),
            notices: vec![notice.clone()],
        };
        for s in [scan(Ok(vec![])), scan(Err("lsof broke".into()))] {
            let view = preview_view(&volume(), SPACE, &[s], Forecast::default(), Utc::now());
            assert_eq!(view.total_bytes, 0);
            assert_eq!(
                view.tasks[0].notices,
                vec![PreviewNotice {
                    path: "/w/stuck".into(),
                    size_text: "3.0 GB".into(),
                    message: "broken".into(),
                    deletable: true,
                }]
            );
        }
    }

    /// api.ts reads a missing `notices` as none, so the key stays optional.
    #[test]
    fn a_task_with_no_notices_sends_no_notices_key() {
        let task = PreviewTask {
            task: "x".into(),
            items: vec![],
            error: None,
            notices: vec![],
        };
        let json = serde_json::to_value(&task).unwrap();
        assert!(json.get("notices").is_none(), "{json}");
    }

    #[test]
    fn preview_groups_by_task_with_total_and_errors_leaving_out_ignored_items() {
        let scans = vec![
            TaskScan {
                task: "node_modules",
                result: Ok(vec![
                    Candidate {
                        path: PathBuf::from("/w/a/node_modules"),
                        bytes: 2_000_000_000,
                        reason: "untouched for 40 days".into(),
                        estimate: Estimate::Exact,
                        eligible_at: None,
                    },
                    Candidate {
                        path: PathBuf::from("/w/b/node_modules"),
                        bytes: 500_000_000,
                        reason: "untouched for 31 days".into(),
                        estimate: Estimate::Exact,
                        eligible_at: None,
                    },
                    Candidate {
                        path: PathBuf::from("/w/c/node_modules"),
                        bytes: 9_000_000_000,
                        reason: "untouched for 90 days".into(),
                        estimate: Estimate::Exact,
                        eligible_at: None,
                    },
                ]),
                ignored: [PathBuf::from("/w/c/node_modules")].into_iter().collect(),
                holds_ignored: Default::default(),
                notices: Vec::new(),
            },
            TaskScan {
                task: "tool_caches",
                result: Ok(vec![Candidate {
                    path: PathBuf::from("uv cache"),
                    bytes: 0,
                    reason: "runs uv cache prune".into(),
                    estimate: Estimate::UpTo(2_600_000_000),
                    eligible_at: None,
                }]),
                ignored: Default::default(),
                holds_ignored: Default::default(),
                notices: Vec::new(),
            },
            TaskScan {
                task: "git_worktrees",
                result: Err("lsof broke".into()),
                ignored: Default::default(),
                holds_ignored: Default::default(),
                notices: Vec::new(),
            },
        ];
        let view = preview_view(&volume(), SPACE, &scans, Forecast::default(), Utc::now());
        assert_eq!(view.total_bytes, 2_500_000_000);
        assert_eq!(view.total_text, "2.5 GB");
        assert_eq!(view.free_text, "20 GB free (2%)");
        assert_eq!(view.tasks[0].items[1].size_text, "500 MB");
        assert!(!view.tasks[0].items[1].ignored);
        assert!(view.tasks[0].items[2].ignored, "ignored items stay listed");
        assert_eq!(view.tasks[1].items[0].size_text, "up to 2.6 GB");
        assert_eq!(view.tasks[2].error.as_deref(), Some("lsof broke"));
    }

    #[test]
    fn protection_view_reports_each_path_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("wt/node_modules");
        std::fs::create_dir_all(&kept).unwrap();
        let ignore = IgnoreList::new(std::slice::from_ref(&kept));
        let paths = [
            dir.path().join("wt"),
            kept.clone(),
            dir.path().join("other"),
        ]
        .map(|p| p.display().to_string());
        assert_eq!(
            protection_view(&ignore, &paths),
            vec![Some("holds_ignored"), Some("ignored"), None]
        );
    }

    #[test]
    fn run_view_reports_success_and_whole_volume_errors() {
        let run = VolumeRun {
            removed: vec![(
                "node_modules",
                Removed {
                    path: PathBuf::from("/w/a/node_modules"),
                    bytes: 2_000_000_000,
                },
            )],
            failed: vec![(
                "git_worktrees",
                PathBuf::from("/w/r/wt"),
                "now in use".into(),
            )],
            skipped: vec![(
                "node_modules",
                PathBuf::from("/w/k/node_modules"),
                "is ignored",
            )],
            stopped: None,
        };
        let ok = run_view("Startup disk", Ok(run));
        assert_eq!(ok.freed_text, "2.0 GB");
        assert_eq!(ok.failed[0].reason, "now in use");
        assert_eq!(ok.skipped[0].reason, "is ignored");
        let failed = run_view(
            "Startup disk",
            Err("another cleanup is already running".into()),
        );
        assert_eq!(
            failed.error.as_deref(),
            Some("another cleanup is already running")
        );
    }

    #[test]
    fn status_marks_low_volumes_and_dedupes_unavailable() {
        let config = config::parse(
            "min_free_gb = 30\nroots = [\"/a\"]\n",
            std::path::Path::new("/u"),
        )
        .unwrap();
        let un = |root: &str| crate::volume::UnavailableRoot {
            root: PathBuf::from(root),
            name: "Projects".into(),
            reason: "not mounted".into(),
            error: None,
        };
        let status = status_view(
            &config,
            &[(volume(), SPACE)],
            &[un("/V/P/a"), un("/V/P/b")],
            true,
        );
        assert!(status.volumes[0].low);
        assert_eq!(status.volumes[0].free_bytes, SPACE.free_bytes);
        assert_eq!(status.volumes[0].total_bytes, SPACE.total_bytes);
        assert_eq!(status.volumes[0].threshold_bytes, 30_000_000_000);
        assert_eq!(status.unavailable, vec!["Projects: not mounted"]);
        assert_eq!(status.mode, Mode::Ask);
        assert!(status.cleaning);
    }
}
