// Typed wrappers for the Rust commands in src-tauri/src/commands.rs.
// The shapes here mirror the serde structs there; keep them in step.
import { getVersion } from '@tauri-apps/api/app'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'

export type Mode = 'auto' | 'ask' | 'off'
export type CargoMode = 'stale' | 'all'
export type Appearance = 'system' | 'light' | 'dark'

export type Threshold = { unit: 'gb'; value: number } | { unit: 'pct'; value: number }

/** The unit letter of an age: minutes, hours or days. */
export type AgeUnit = 'm' | 'h' | 'd'

export const AGE_UNITS: readonly AgeUnit[] = ['m', 'h', 'd']

export function isAgeUnit(text: string): text is AgeUnit {
  return (AGE_UNITS as readonly string[]).includes(text)
}

/**
 * An age as the config writes it: a whole number and a unit letter, such as
 * `"30m"`, `"6h"` or `"14d"`. The backend checks it when settings are saved.
 */
export type AgeText = string

/**
 * Splits an age into the number as typed and its unit. A half-typed age, such
 * as `"d"` after the number was cleared, gives empty digits, so the field shows
 * what the user left in it. An unknown unit reads as days, the old default.
 */
export function splitAge(text: AgeText): { digits: string; unit: AgeUnit } {
  const last = text.slice(-1)
  return isAgeUnit(last)
    ? { digits: text.slice(0, -1), unit: last }
    : { digits: text, unit: 'd' }
}

/**
 * True when `text` is an age the backend accepts: a whole number and a unit
 * letter. At most 19 digits, so the number always fits the backend's u64.
 */
export function isValidAge(text: AgeText): boolean {
  return /^\d{1,19}[mhd]$/.test(text)
}

const MINUTES_PER_UNIT: Record<AgeUnit, number> = { m: 1, h: 60, d: 1440 }

/** The length of a valid age in minutes, or null while it is not valid. */
export function ageMinutes(text: AgeText): number | null {
  if (!isValidAge(text)) return null
  const { digits, unit } = splitAge(text)
  return Number(digits) * MINUTES_PER_UNIT[unit]
}

/** Joins a number, as typed, and a unit into an age. */
export function joinAge(digits: string, unit: AgeUnit): AgeText {
  return `${digits.trim()}${unit}`
}

export type Task =
  | { type: 'git_worktrees'; enabled: boolean; stale_after: AgeText; min_idle: AgeText }
  | {
      type: 'node_modules'
      enabled: boolean
      stale_after: AgeText
      prune_package_caches: boolean
    }
  | { type: 'cargo_clean'; enabled: boolean; mode: CargoMode; stale_after: AgeText; depth?: number }
  | { type: 'python_venv'; enabled: boolean; stale_after: AgeText }
  | { type: 'build_output'; enabled: boolean; stale_after: AgeText; dirs: string[] }
  | {
      type: 'tool_caches'
      enabled: boolean
      uv: boolean
      homebrew: boolean
      simulators: boolean
      bun: boolean
      go_build: boolean
      go_modules: boolean
    }
  | { type: 'command'; enabled: boolean; name: string; run: string; timeout_secs: number }

export type TaskType = Task['type']

export interface Settings {
  poll_minutes: number
  threshold: Threshold
  recover_margin_gb: number
  cooldown_minutes: number
  mode: Mode
  /** Daily scan time as `HH:MM`, or null when the daily scan is off. */
  daily_scan: string | null
  appearance: Appearance
  /** Check for updates daily and install them without asking. */
  auto_update: boolean
  roots: string[]
  exclude: string[]
  /** Names whose changes do not count as work: the defaults unless the file sets its own. */
  activity_ignore: string[]
  tasks: Task[]
}

export interface PreviewItem {
  path: string
  bytes: number
  size_text: string
  reason: string
  /** In the config's `ignore` list: shown, but never removed. */
  ignored: boolean
  /** Holds a folder in the `ignore` list, so it is never removed either. */
  holds_ignored: boolean
}

/** Something only a person can deal with. No clean removes it, and it is never counted. */
export interface PreviewNotice {
  path: string
  size_text: string
  message: string
  /** Offers Delete, which moves the folder to the Trash. */
  deletable: boolean
}

export interface PreviewTask {
  task: TaskType
  items: PreviewItem[]
  error: string | null
  /** Left out when there are none. */
  notices?: PreviewNotice[]
}

export interface VolumePreview {
  name: string
  mount: string
  free_text: string
  tasks: PreviewTask[]
  total_bytes: number
  total_text: string
  /** RFC 3339 time the scan of this volume started. A stored scan can be hours old. */
  scanned_at: string
  /** What becomes cleanable over the next week if nothing changes. For the Upcoming tab. */
  forecast: Forecast
}

/** One item in a forecast. Mirrors `ForecastItem` in src-tauri/src/forecast.rs. */
export interface ForecastItem {
  task: TaskType
  path: string
  bytes: number
  size_text: string
  /** Worded as at the end of the forecast, so the Upcoming tab shows `eligible_at` instead. */
  reason: string
  /** RFC 3339 time it becomes cleanable; null for items due on every run. */
  eligible_at: string | null
  ignored: boolean
  holds_ignored: boolean
}

/**
 * The items that become cleanable after the previous window ends, up to
 * `hours` after the scan. Ignored items are listed but left out of the counts.
 */
export interface ForecastWindow {
  hours: number
  items: ForecastItem[]
  count: number
  bytes: number
  bytes_text: string
  /** From the scan to the end of this window. */
  total_bytes: number
  total_text: string
}

/** One volume's forecast. Mirrors `Forecast` in src-tauri/src/forecast.rs. */
export interface Forecast {
  /** Ends at 1, 6, 24 and 168 hours after the scan, in order. */
  windows: ForecastWindow[]
  /** Items with no age rule, such as tool caches. Every clean includes them. */
  every_run: ForecastItem[]
  /** Tasks whose forecast scan failed. */
  errors: { task: TaskType; error: string }[]
}

export interface Selection {
  mount: string
  paths: string[]
}

export interface RunResult {
  name: string
  freed_text: string
  removed: { task: TaskType; path: string; size_text: string }[]
  failed: { task: TaskType; path: string; reason: string }[]
  /** Left alone because the ignore list protects them. */
  skipped: { task: TaskType; path: string; reason: string }[]
  stopped: string | null
  error: string | null
}

export interface HistoryEntry {
  time: string
  task: TaskType
  volume: string
  path: string
  bytes: number
}

/** Everything Picard has removed, summed from history.jsonl. */
export interface Totals {
  bytes: number
  items: number
  /** The oldest removal, or null when nothing has been removed. */
  since: string | null
}

export interface VolumeStatus {
  name: string
  mount: string
  /** For example "112 GB free (23%)". */
  free_text: string
  free_bytes: number
  total_bytes: number
  /** This volume's low-space threshold, in bytes. */
  threshold_bytes: number
  /** Free space is below this volume's threshold. */
  low: boolean
}

/** Every mounted volume that holds a configured root. Reads free space only; no scan. */
export interface Status {
  mode: Mode
  volumes: VolumeStatus[]
  /** "Projects: not mounted", one per unavailable root. */
  unavailable: string[]
  /** A cleanup is running, from this window or in the background. */
  cleaning: boolean
}

/**
 * Where the shared preview scan is. Mirrors `ScanPhase` in preview_scans.rs.
 * `since` is when the phase began, as RFC 3339. A scan asked for during a
 * clean waits for it to end. `ticket` is the one the page sent with its own
 * Scan, and null for any other scan.
 */
export type ScanPhase =
  | { state: 'idle' }
  | { state: 'waiting_for_clean'; since: string; ticket: number | null }
  | { state: 'scanning'; since: string; ticket: number | null }

export const getStatus = () => invoke<Status>('get_status')
export const getSettings = () => invoke<Settings>('get_settings')
/** The config's `appearance`, read without loading the whole form. */
export const getAppearance = () => invoke<Appearance>('get_appearance')
export const saveSettings = (settings: Settings) => invoke<void>('save_settings', { settings })
/**
 * Scans every volume, waiting first for any running clean to end. Resolves to
 * null when the scan was cancelled. `ticket` comes back in the scan's phase.
 */
export const preview = (ticket: number) =>
  invoke<VolumePreview[] | null>('preview', { ticket })
/** Where the shared preview scan is, whoever started it. */
export const getScanState = () => invoke<ScanPhase>('get_scan_state')
/** Cancels the running preview scan, whoever started it. Harmless when none runs. */
export const cancelScan = () => invoke<void>('cancel_scan')
/** The latest scan of each volume, including the one behind a notification. No scan runs. */
export const getLastPreview = () => invoke<VolumePreview[]>('get_last_preview')
export const runSelected = (selections: Selection[]) =>
  invoke<RunResult[]>('run_selected', { selections })
export const getHistory = (limit: number) => invoke<HistoryEntry[]>('get_history', { limit })
export const getTotals = () => invoke<Totals>('get_totals')
/** The default `activity_ignore` names, for Restore defaults. */
export const getNotActivity = () => invoke<string[]>('get_not_activity')
/** The config's `ignore` list as written, so `~/…` stays `~/…`. */
export const getIgnored = () => invoke<string[]>('get_ignored')
/** Adds a folder to the `ignore` list, or takes it off. Safe to repeat. */
export const setIgnored = (path: string, ignored: boolean) =>
  invoke<void>('set_ignored', { path, ignored })

export type Protection = 'ignored' | 'holds_ignored' | null

/** How the current ignore list protects each path, in order. Reads the config only; no scan. */
export const getProtection = (paths: string[]) =>
  invoke<Protection[]>('get_protection', { paths })

// The Clean and Settings tabs share one window and both edit the ignore list,
// so each tells the other when it changes. A DOM event is enough: they run in
// the same page.
const IGNORE_CHANGED = 'picard:ignore-changed'

export interface IgnoreChange {
  /** The path as the sending tab knows it: absolute from Clean, as written from Settings. */
  path: string
  ignored: boolean
  source: 'clean' | 'settings'
}

export function notifyIgnoreChanged(change: IgnoreChange): void {
  window.dispatchEvent(new CustomEvent<IgnoreChange>(IGNORE_CHANGED, { detail: change }))
}

/** Calls `handler` when either tab changes the ignore list. Returns an unlisten function. */
export function onIgnoreChanged(handler: (change: IgnoreChange) => void): () => void {
  const listener = (e: Event) => handler((e as CustomEvent<IgnoreChange>).detail)
  window.addEventListener(IGNORE_CHANGED, listener)
  return () => window.removeEventListener(IGNORE_CHANGED, listener)
}

/** Opens the folder picker; resolves to `~/…` or an absolute path, or null if cancelled. */
export const pickFolder = () => invoke<string | null>('pick_folder')
export const getLaunchAtLogin = () => invoke<boolean>('get_launch_at_login')
export const setLaunchAtLogin = (enabled: boolean) =>
  invoke<void>('set_launch_at_login', { enabled })

export const TASK_LABELS: Record<TaskType, string> = {
  git_worktrees: 'Git worktrees',
  node_modules: 'node_modules',
  cargo_clean: 'Cargo target folders',
  python_venv: 'Python virtualenvs',
  build_output: 'Ignored build output',
  tool_caches: 'Tool caches',
  command: 'Custom command',
}

/** Defaults for a newly added task, matching the Rust config defaults. */
export function newTask(type: TaskType): Task {
  switch (type) {
    case 'git_worktrees':
      return { type, enabled: true, stale_after: '14d', min_idle: '30m' }
    case 'node_modules':
      return { type, enabled: true, stale_after: '30d', prune_package_caches: false }
    case 'cargo_clean':
      return { type, enabled: true, mode: 'stale', stale_after: '14d' }
    case 'python_venv':
      return { type, enabled: true, stale_after: '30d' }
    case 'build_output':
      return {
        type,
        enabled: true,
        stale_after: '30d',
        dirs: ['dist', 'build', '.next', 'vendor', '.terraform', 'target'],
      }
    case 'tool_caches':
      return {
        type,
        enabled: true,
        uv: true,
        homebrew: true,
        simulators: true,
        bun: true,
        go_build: true,
        go_modules: true,
      }
    case 'command':
      return { type, enabled: false, name: 'My cleanup', run: '', timeout_secs: 600 }
  }
}

/**
 * Task types that Settings always lists, once each. `command` is the
 * exception: you can have none or several, so it is added by hand.
 */
export const BUILT_IN_TASKS = [
  'git_worktrees',
  'node_modules',
  'cargo_clean',
  'python_venv',
  'build_output',
  'tool_caches',
] as const satisfies readonly TaskType[]

/**
 * Appends each built-in task missing from `tasks`, switched off and with its
 * defaults, so Settings shows every task with a checkbox. Existing tasks keep
 * their order and options.
 */
export function withEveryBuiltIn(tasks: Task[]): Task[] {
  const present = new Set(tasks.map((t) => t.type))
  const missing = BUILT_IN_TASKS.filter((type) => !present.has(type)).map(
    (type): Task => ({ ...newTask(type), enabled: false }),
  )
  return [...tasks, ...missing]
}

/**
 * Where the updater is. Mirrors `UpdateStatus` in updater.rs.
 * `ready` means the new version is on disk and the running copy is still the old one.
 */
export type UpdateStatus =
  | { state: 'idle' }
  | { state: 'checking' }
  | { state: 'up_to_date' }
  | { state: 'available'; version: string }
  | { state: 'downloading'; version: string }
  | { state: 'ready'; version: string }
  | { state: 'failed'; message: string; stage: 'check' | 'install' }

/** The pages the About tab may open. The URLs live in about.rs, not here. */
export type Link = 'website' | 'issues' | 'latest_release'

/** The version Picard was built as, from tauri.conf.json. */
export const appVersion = () => getVersion()
/**
 * Asks for a newer version, and installs it when automatic updates are on.
 * Resolves to the status afterwards. A failure is a `failed` status, not a rejection.
 */
export const checkForUpdate = () => invoke<UpdateStatus>('check_for_update')
/** Installs the version a check left as `available`. */
export const installUpdate = () => invoke<UpdateStatus>('install_update')
/** Restarts Picard into the installed version. Rejects while a cleanup is running. */
export const restartToUpdate = () => invoke<void>('restart_to_update')
export const openLink = (link: Link) => invoke<void>('open_link', { link })
/** Shows a notice's folder in Finder. */
export const revealNotice = (path: string) => invoke<void>('reveal_notice', { path })
/** Moves a broken worktree to the Trash. The backend judges it again and may refuse. */
export const deleteNotice = (path: string) => invoke<void>('delete_notice', { path })

/**
 * Makes the page light, dark, or follow macOS. app.css keys its palettes on
 * `data-theme`. The Rust side sets the title bar to match.
 */
export function applyAppearance(appearance: Appearance): void {
  const root = document.documentElement
  if (appearance === 'system') delete root.dataset.theme
  else root.dataset.theme = appearance
}

/** Closes the window this page is in. */
export const closeWindow = () => getCurrentWindow().close()

/**
 * Calls `handler` with a tab id when the menu bar asks the open window to
 * switch tabs (see src-tauri/src/windows.rs). Resolves to an unlisten function.
 */
export const onShowTab = (handler: (tab: string) => void) =>
  getCurrentWebviewWindow().listen<string>('show-tab', (e) => handler(e.payload))

/**
 * Calls `handler` each time the update status changes, including changes made
 * by the background check (see src-tauri/src/updater.rs). Resolves to an
 * unlisten function.
 */
export const onUpdateStatus = (handler: (status: UpdateStatus) => void) =>
  getCurrentWebviewWindow().listen<UpdateStatus>('update-status', (e) => handler(e.payload))

/**
 * Calls `handler` when `history.jsonl` changes: a clean from this window, auto
 * mode, the daily scan or the CLI removed something (see `start_watchers` in
 * src-tauri/src/poll.rs). Resolves to an unlisten function.
 */
export const onHistoryChanged = (handler: () => void) =>
  getCurrentWebviewWindow().listen('history-changed', () => handler())

/**
 * Calls `handler` each time the poll loop has read free space: every 30
 * seconds while this window is open, and when the menu opens, a scan ends or
 * a clean is recorded (see `Poller::show` in src-tauri/src/poll.rs). Resolves
 * to an unlisten function.
 */
export const onStatusChanged = (handler: () => void) =>
  getCurrentWebviewWindow().listen('status-changed', () => handler())

/**
 * Calls `handler` when the stored previews change: any preview scan stored
 * one, or a background clean dropped one (see `scan_with` in
 * src-tauri/src/preview_scans.rs). Resolves to an unlisten function.
 */
export const onPreviewChanged = (handler: () => void) =>
  getCurrentWebviewWindow().listen('preview-changed', () => handler())

/**
 * Calls `handler` each time the shared preview scan changes phase, including
 * scans the page did not start: a notification's estimate or the rescan after
 * a background clean (see src-tauri/src/preview_scans.rs). Resolves to an
 * unlisten function.
 */
export const onScanChanged = (handler: (phase: ScanPhase) => void) =>
  getCurrentWebviewWindow().listen<ScanPhase>('scan-changed', (e) => handler(e.payload))

/**
 * Calls `handler` when the first cleanup starts and when the last one ends,
 * wherever it runs. Resolves to an unlisten function.
 */
export const onCleaningChanged = (handler: (cleaning: boolean) => void) =>
  getCurrentWebviewWindow().listen<boolean>('cleaning-changed', (e) => handler(e.payload))

/** Errors from invoke arrive as strings; anything else is shown as-is. */
export function errorText(e: unknown): string {
  if (typeof e === 'string') return e
  if (e instanceof Error) return e.message
  // JSON.stringify gives undefined for undefined, functions and symbols, and
  // throws a TypeError for a BigInt or a circular object. This runs inside
  // catch blocks, so it must not throw.
  try {
    return JSON.stringify(e) ?? String(e)
  } catch (err) {
    if (err instanceof TypeError) return String(e)
    throw err
  }
}

/** Replaces the home folder with `~`. */
export function tildePath(path: string): string {
  return path.replace(/^\/Users\/[^/]+(?=\/|$)/, '~')
}

/**
 * A path short enough for one line: the first two parts after the home
 * folder, then `…`, then the last four, which keep the repo or project name
 * (for example `harmony-proxy/.claude/worktrees/agent-…`).
 */
export function shortPath(path: string): string {
  const parts = tildePath(path).split('/')
  if (parts.length <= 7) return parts.join('/')
  return [...parts.slice(0, 2), '…', ...parts.slice(-4)].join('/')
}

/** Task types whose items are folders, and so can be ignored. */
export const IGNORABLE_TASKS: readonly TaskType[] = [
  'git_worktrees',
  'node_modules',
  'cargo_clean',
  'python_venv',
  'build_output',
]

/** The most telling name for a candidate: its project, or the worktree itself. */
export function itemTitle(task: TaskType, path: string): string {
  const parts = path.split('/').filter(Boolean)
  if (task === 'command') return path.replace(/^command: /, '')
  if (task === 'tool_caches') return path
  if (task === 'git_worktrees') return parts.at(-1) ?? path
  // node_modules, target, virtualenvs and build output live directly inside the project folder; its
  // parent is included because names like `ts` or `web` say little alone.
  return parts.slice(-3, -1).join('/') || path
}

export function formatBytes(bytes: number): string {
  const GB = 1e9
  if (bytes >= 1e12) return `${(bytes / 1e12).toFixed(1)} TB`
  if (bytes >= 10 * GB) return `${Math.round(bytes / GB)} GB`
  if (bytes >= GB) return `${(bytes / GB).toFixed(1)} GB`
  return `${Math.round(bytes / 1e6)} MB`
}

/** The Clean tab's headroom meter: segment widths and the pin, in percent of its length. */
export interface Headroom {
  free: number
  selected: number
  /** Found but not selected. */
  found: number
  /** Where the threshold sits, or null when it lies past the end of the meter. */
  pin: number | null
  /** The meter's full length: free space now plus everything found. */
  scaleBytes: number
}

/**
 * Lays out the headroom meter for one volume. Its scale is the most the volume
 * could have free after a clean, so used space is left out: nothing on the page
 * changes it, and it would shrink the part the user is deciding on to a sliver.
 * `selectedBytes` is capped at `foundBytes`, since only found items can be ticked.
 */
export function headroom(
  freeBytes: number,
  selectedBytes: number,
  foundBytes: number,
  thresholdBytes: number,
): Headroom {
  const selected = Math.min(selectedBytes, foundBytes)
  const scaleBytes = freeBytes + foundBytes
  if (scaleBytes <= 0) return { free: 0, selected: 0, found: 0, pin: null, scaleBytes: 0 }
  const pct = (bytes: number) => (bytes / scaleBytes) * 100
  return {
    free: pct(freeBytes),
    selected: pct(selected),
    found: pct(foundBytes - selected),
    pin: thresholdBytes <= scaleBytes ? pct(thresholdBytes) : null,
    scaleBytes,
  }
}

/** "Up to 42 GB free after this clean", and whether that still falls short of the threshold. */
export function afterCleanText(freeBytes: number, selectedBytes: number, thresholdBytes: number): string {
  if (selectedBytes <= 0) return 'Nothing selected yet'
  const after = freeBytes + selectedBytes
  const short = after < thresholdBytes ? ', still below your threshold' : ''
  return `Up to ${formatBytes(after)} free after this clean${short}`
}

/**
 * The Clean tab's "Last cleaned" figure for a removal at `time`: the day as
 * "29 Nov" (with the year when it is not this year), and a caption that says
 * how long ago, in calendar days on the local clock.
 */
export function lastCleanedText(time: string, now: Date): { day: string; caption: string } {
  const when = new Date(time)
  const sameYear = when.getFullYear() === now.getFullYear()
  const day = when.toLocaleDateString(undefined, {
    day: 'numeric',
    month: 'short',
    ...(sameYear ? {} : { year: 'numeric' }),
  })
  const midnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime()
  const days = Math.round((midnight(now) - midnight(when)) / 86_400_000)
  const clock = when.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
  if (days <= 0) return { day, caption: `Today, ${clock}` }
  if (days === 1) return { day, caption: `Yesterday, ${clock}` }
  return { day, caption: `${days} days ago` }
}

/**
 * Sets each forecast window's count, size and running total from its items,
 * leaving out ignored items and those holding one. Mirrors `Forecast::recount`
 * in src-tauri/src/forecast.rs, for when the ignore list changes after a scan.
 */
export function recountForecast(forecast: Forecast): void {
  let running = 0
  for (const w of forecast.windows) {
    const open = w.items.filter((i) => !i.ignored && !i.holds_ignored)
    w.count = open.length
    w.bytes = open.reduce((sum, i) => sum + i.bytes, 0)
    w.bytes_text = formatBytes(w.bytes)
    running += w.bytes
    w.total_bytes = running
    w.total_text = formatBytes(running)
  }
}

/** A span of hours as words: "1 hour", "6 hours", "7 days". */
function hoursText(hours: number): string {
  if (hours >= 24 && hours % 24 === 0) {
    const days = hours / 24
    return days === 1 ? '24 hours' : `${days} days`
  }
  return hours === 1 ? '1 hour' : `${hours} hours`
}

/**
 * The Upcoming tab's name for the window that ends `hours` after the scan
 * and starts at `previous` hours: "Within 1 hour", "1 to 6 hours",
 * "6 to 24 hours", "1 to 7 days".
 */
export function forecastWindowLabel(previous: number, hours: number): string {
  if (previous <= 0) return `Within ${hoursText(hours)}`
  if (hours % 24 === 0 && previous % 24 === 0 && hours > 24) {
    return `${previous / 24} to ${hours / 24} days`
  }
  return `${previous} to ${hoursText(hours)}`
}

/**
 * When a forecast item becomes cleanable, by the local clock: "today, 14:30",
 * "tomorrow, 09:00", or "Tue 27 Oct, 14:30".
 */
export function cleanableFromText(time: string, now: Date): string {
  const when = new Date(time)
  const clock = when.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
  const midnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime()
  const days = Math.round((midnight(when) - midnight(now)) / 86_400_000)
  if (days === 0) return `today, ${clock}`
  if (days === 1) return `tomorrow, ${clock}`
  const day = when.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short' })
  return `${day}, ${clock}`
}

/** Every age a task holds, so the window can check them before saving. */
export function taskAges(task: Task): AgeText[] {
  switch (task.type) {
    case 'git_worktrees':
      return [task.stale_after, task.min_idle]
    case 'node_modules':
    case 'cargo_clean':
    case 'python_venv':
    case 'build_output':
      return [task.stale_after]
    case 'tool_caches':
    case 'command':
      return []
  }
}
