import { describe, expect, it, vi } from 'vitest'
import {
  afterCleanText,
  ageMinutes,
  applyAppearance,
  BUILT_IN_TASKS,
  cleanableFromText,
  errorText,
  forecastWindowLabel,
  lastCleanedText,
  formatBytes,
  getAppearance,
  getNotActivity,
  getProtection,
  headroom,
  isValidAge,
  itemTitle,
  joinAge,
  newTask,
  recountForecast,
  notifyIgnoreChanged,
  onIgnoreChanged,
  runSelected,
  saveSettings,
  setIgnored,
  shortPath,
  splitAge,
  taskAges,
  tildePath,
  withEveryBuiltIn,
  type Forecast,
  type IgnoreChange,
  type Settings,
  type Task,
  type TaskType,
} from './api'
import { fakeBackend } from './fake-backend'

describe('tildePath', () => {
  it('replaces the home folder with ~', () => {
    expect(tildePath('/Users/alice/working/picard')).toBe('~/working/picard')
  })

  it('replaces the home folder itself', () => {
    expect(tildePath('/Users/alice')).toBe('~')
  })

  it('leaves paths outside /Users alone', () => {
    expect(tildePath('/Volumes/Work/Users/alice/x')).toBe('/Volumes/Work/Users/alice/x')
    expect(tildePath('/opt/homebrew')).toBe('/opt/homebrew')
  })
})

describe('shortPath', () => {
  it('keeps a path of up to seven parts whole', () => {
    expect(shortPath('/Users/alice/a/b/c/d/e/f')).toBe('~/a/b/c/d/e/f')
  })

  it('elides the middle of a longer path, keeping the last four parts', () => {
    expect(shortPath('/Users/alice/working/harmony-proxy/.claude/worktrees/agent-1/src/x')).toBe(
      '~/working/…/worktrees/agent-1/src/x',
    )
  })

  it('works on paths outside the home folder', () => {
    expect(shortPath('/Volumes/Work/a/b/c/d/e/f')).toBe('/Volumes/…/c/d/e/f')
  })
})

describe('itemTitle', () => {
  it('names a worktree by its own folder', () => {
    expect(itemTitle('git_worktrees', '/Users/a/repo/.claude/worktrees/feature-x')).toBe(
      'feature-x',
    )
  })

  it('names folder candidates by their project and its parent', () => {
    expect(itemTitle('node_modules', '/Users/a/working/shop/web/node_modules')).toBe('shop/web')
    expect(itemTitle('cargo_clean', '/Users/a/working/picard/target')).toBe('working/picard')
  })

  it('falls back to the path when there is no parent to name', () => {
    expect(itemTitle('node_modules', 'node_modules')).toBe('node_modules')
    expect(itemTitle('git_worktrees', '/')).toBe('/')
  })

  it('strips the command prefix and keeps tool caches as written', () => {
    expect(itemTitle('command', 'command: Docker prune')).toBe('Docker prune')
    expect(itemTitle('tool_caches', 'Homebrew')).toBe('Homebrew')
  })
})

describe('applyAppearance', () => {
  it('forces light or dark, and System removes the override', () => {
    const root = document.documentElement
    applyAppearance('dark')
    expect(root.dataset.theme).toBe('dark')
    applyAppearance('light')
    expect(root.dataset.theme).toBe('light')
    applyAppearance('system')
    expect(root.hasAttribute('data-theme')).toBe(false)
  })
})

describe('formatBytes', () => {
  it.each([
    [0, '0 MB'],
    [12_345_678, '12 MB'],
    [1e9, '1.0 GB'],
    [2.46e9, '2.5 GB'],
    [10e9, '10 GB'],
    [123.4e9, '123 GB'],
    [1e12, '1.0 TB'],
    [1.56e12, '1.6 TB'],
  ])('formats %d bytes as %s', (bytes, text) => {
    expect(formatBytes(bytes)).toBe(text)
  })
})

describe('headroom', () => {
  it('scales the meter to free space plus everything found', () => {
    expect(headroom(20e9, 10e9, 30e9, 25e9)).toEqual({
      free: 40,
      selected: 20,
      found: 40,
      pin: 50,
      scaleBytes: 50e9,
    })
  })

  it('leaves out the pin when no clean could reach the threshold', () => {
    expect(headroom(10e9, 0, 10e9, 30e9).pin).toBeNull()
  })

  it('never shows more selected than found', () => {
    const h = headroom(10e9, 15e9, 10e9, 5e9)
    expect([h.selected, h.found]).toEqual([50, 0])
  })

  it('draws an empty meter when nothing is free and nothing was found', () => {
    expect(headroom(0, 0, 0, 30e9)).toEqual({ free: 0, selected: 0, found: 0, pin: null, scaleBytes: 0 })
  })
})

describe('afterCleanText', () => {
  it('says how much would be free after the clean', () => {
    expect(afterCleanText(24e9, 18e9, 30e9)).toBe('Up to 42 GB free after this clean')
  })

  it('says when the clean would still leave the volume below its threshold', () => {
    expect(afterCleanText(10e9, 5e9, 30e9)).toBe(
      'Up to 15 GB free after this clean, still below your threshold',
    )
  })

  it('says when nothing is selected', () => {
    expect(afterCleanText(24e9, 0, 30e9)).toBe('Nothing selected yet')
  })
})

describe('lastCleanedText', () => {
  const now = new Date(2026, 10, 29, 15, 0)
  const clock = (d: Date) => d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
  const day = (d: Date, year = false) =>
    d.toLocaleDateString(undefined, { day: 'numeric', month: 'short', ...(year ? { year: 'numeric' } : {}) })

  it('says today with the time for a clean earlier today', () => {
    const when = new Date(2026, 10, 29, 9, 1)
    expect(lastCleanedText(when.toISOString(), now)).toEqual({ day: day(when), caption: `Today, ${clock(when)}` })
  })

  it('says yesterday for a clean late the day before, even under 24 hours ago', () => {
    const when = new Date(2026, 10, 28, 23, 30)
    expect(lastCleanedText(when.toISOString(), now)).toEqual({
      day: day(when),
      caption: `Yesterday, ${clock(when)}`,
    })
  })

  it('counts calendar days for an older clean', () => {
    const when = new Date(2026, 10, 19, 20, 0)
    expect(lastCleanedText(when.toISOString(), now)).toEqual({ day: day(when), caption: '10 days ago' })
  })

  it('adds the year for a clean in an earlier year', () => {
    const when = new Date(2025, 11, 31, 12, 0)
    expect(lastCleanedText(when.toISOString(), now).day).toBe(day(when, true))
  })
})

describe('errorText', () => {
  it('passes strings from invoke through', () => {
    expect(errorText('config.toml: bad threshold')).toBe('config.toml: bad threshold')
  })

  it('uses the message of an Error', () => {
    expect(errorText(new Error('boom'))).toBe('boom')
  })

  it('shows anything else as JSON', () => {
    expect(errorText({ code: 2 })).toBe('{"code":2}')
  })

  it('still returns text for values JSON cannot show', () => {
    expect(errorText(undefined)).toBe('undefined')
  })

  it('returns text instead of throwing for values JSON rejects', () => {
    const circular: { self?: unknown } = {}
    circular.self = circular
    expect(errorText(10n)).toBe('10')
    expect(errorText(circular)).toBe('[object Object]')
  })
})

describe('newTask', () => {
  const types: TaskType[] = [...BUILT_IN_TASKS, 'command']

  it.each(types)('makes a %s task of that type', (type) => {
    expect(newTask(type).type).toBe(type)
  })

  it('starts a custom command switched off, so an empty command never runs', () => {
    expect(newTask('command')).toMatchObject({ enabled: false, run: '' })
  })

  it('returns a fresh object each time', () => {
    const first = newTask('build_output')
    if (first.type !== 'build_output') throw new Error('expected a build_output task')
    first.dirs.push('out')
    const second = newTask('build_output')
    if (second.type !== 'build_output') throw new Error('expected a build_output task')
    expect(second.dirs).toEqual([
      'dist',
      'build',
      '.next',
      'vendor',
      '.terraform',
      'target',
    ])
  })
})

describe('withEveryBuiltIn', () => {
  it('adds every built-in task, switched off, to an empty list', () => {
    const tasks = withEveryBuiltIn([])
    expect(tasks.map((t) => t.type)).toEqual([...BUILT_IN_TASKS])
    expect(tasks.every((t) => !t.enabled)).toBe(true)
  })

  it('keeps existing tasks first, in order, with their options', () => {
    const existing: Task[] = [
      { type: 'command', enabled: true, name: 'Prune', run: 'docker system prune -f', timeout_secs: 60 },
      { type: 'node_modules', enabled: true, stale_after: '7d', prune_package_caches: true },
    ]
    const tasks = withEveryBuiltIn(existing)
    expect(tasks.slice(0, 2)).toEqual(existing)
    expect(tasks.slice(2).map((t) => t.type)).toEqual([
      'git_worktrees',
      'cargo_clean',
      'python_venv',
      'build_output',
      'tool_caches',
    ])
  })

  it('adds nothing when every built-in task is present', () => {
    const all = BUILT_IN_TASKS.map(newTask)
    expect(withEveryBuiltIn(all)).toEqual(all)
  })
})

describe('ignore-change events', () => {
  it('delivers a change to every listener until it unlistens', () => {
    const handler = vi.fn<(change: IgnoreChange) => void>()
    const unlisten = onIgnoreChanged(handler)
    const change: IgnoreChange = { path: '/Users/a/p/node_modules', ignored: true, source: 'clean' }

    notifyIgnoreChanged(change)
    expect(handler).toHaveBeenCalledExactlyOnceWith(change)

    unlisten()
    notifyIgnoreChanged({ ...change, ignored: false })
    expect(handler).toHaveBeenCalledOnce()
  })
})

// The Rust side reads these argument names, so a rename here breaks the call.
describe('backend commands', () => {
  it('reads the appearance with get_appearance', async () => {
    const { sent } = fakeBackend({ get_appearance: () => 'dark' })
    await expect(getAppearance()).resolves.toBe('dark')
    expect(sent('get_appearance')).toEqual([{}])
  })

  it('sends set_ignored with path and ignored', async () => {
    const { sent } = fakeBackend({ set_ignored: () => null })
    await setIgnored('~/keep', true)
    expect(sent('set_ignored')).toEqual([{ path: '~/keep', ignored: true }])
  })

  it('sends get_protection with the paths in order', async () => {
    const { sent } = fakeBackend({ get_protection: () => ['ignored', null] })
    await expect(getProtection(['/a', '/b'])).resolves.toEqual(['ignored', null])
    expect(sent('get_protection')).toEqual([{ paths: ['/a', '/b'] }])
  })

  it('sends run_selected with the selections', async () => {
    const { sent } = fakeBackend({ run_selected: () => [] })
    await runSelected([{ mount: '/', paths: ['/x'] }])
    expect(sent('run_selected')).toEqual([{ selections: [{ mount: '/', paths: ['/x'] }] }])
  })

  it('sends save_settings with the settings', async () => {
    const { sent } = fakeBackend({ save_settings: () => null })
    const settings: Settings = {
      poll_minutes: 5,
      threshold: { unit: 'gb', value: 30 },
      recover_margin_gb: 10,
      cooldown_minutes: 60,
      mode: 'ask',
      daily_scan: null,
      appearance: 'system',
      auto_update: true,
      roots: ['~/working'],
      exclude: [],
      activity_ignore: [],
      tasks: [],
    }
    await saveSettings(settings)
    expect(sent('save_settings')).toEqual([{ settings }])
  })

  it('asks get_not_activity for the built-in names, with no arguments', async () => {
    const { sent } = fakeBackend({ get_not_activity: () => ['.claude'] })
    expect(await getNotActivity()).toEqual(['.claude'])
    expect(sent('get_not_activity')).toHaveLength(1)
  })
})

describe('ages', () => {
  it('splits an age into its number and unit', () => {
    expect(splitAge('30m')).toEqual({ digits: '30', unit: 'm' })
    expect(splitAge('6h')).toEqual({ digits: '6', unit: 'h' })
    expect(splitAge('14d')).toEqual({ digits: '14', unit: 'd' })
    expect(splitAge('d')).toEqual({ digits: '', unit: 'd' })
  })

  it('accepts only a whole number and a unit', () => {
    for (const ok of ['0m', '6h', '14d', '9999999999999999999d']) expect(isValidAge(ok)).toBe(true)
    for (const bad of ['d', '1.5h', '-1d', '1e3d', '6', '6s', ' 6h', '99999999999999999999d']) expect(isValidAge(bad)).toBe(false)
  })

  it('gives the length of a valid age in minutes', () => {
    expect(ageMinutes('45m')).toBe(45)
    expect(ageMinutes('2h')).toBe(120)
    expect(ageMinutes('1d')).toBe(1440)
    expect(ageMinutes('1.5h')).toBeNull()
  })

  it('lists the ages each task holds', () => {
    expect(taskAges(newTask('git_worktrees'))).toEqual(['14d', '30m'])
    expect(taskAges(newTask('cargo_clean'))).toEqual(['14d'])
    expect(taskAges(newTask('command'))).toEqual([])
  })

  it('joins a number and a unit back into an age', () => {
    expect(joinAge('6', 'h')).toBe('6h')
    expect(joinAge(' 14 ', 'd')).toBe('14d')
    expect(joinAge('', 'm')).toBe('m')
  })
})

describe('forecastWindowLabel', () => {
  it('names each Upcoming window from where it starts and ends', () => {
    expect(forecastWindowLabel(0, 1)).toBe('Within 1 hour')
    expect(forecastWindowLabel(1, 6)).toBe('1 to 6 hours')
    expect(forecastWindowLabel(6, 24)).toBe('6 to 24 hours')
    expect(forecastWindowLabel(24, 168)).toBe('1 to 7 days')
  })
})

describe('cleanableFromText', () => {
  const now = new Date(2026, 10, 29, 15, 0)
  const clock = (d: Date) => d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })

  it('says today or tomorrow by the local calendar', () => {
    const later = new Date(2026, 10, 29, 23, 10)
    expect(cleanableFromText(later.toISOString(), now)).toBe(`today, ${clock(later)}`)
    const early = new Date(2026, 10, 30, 0, 30)
    expect(cleanableFromText(early.toISOString(), now)).toBe(`tomorrow, ${clock(early)}`)
  })

  it('names the day for anything further off', () => {
    const when = new Date(2026, 11, 3, 9, 0)
    const day = when.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short' })
    expect(cleanableFromText(when.toISOString(), now)).toBe(`${day}, ${clock(when)}`)
  })
})

describe('recountForecast', () => {
  const it_ = (path: string, bytes: number, ignored = false, holds_ignored = false) => ({
    task: 'node_modules' as const,
    path,
    bytes,
    size_text: '',
    reason: '',
    eligible_at: '2026-10-22T09:30:00Z',
    ignored,
    holds_ignored,
  })
  const win = (hours: number, items: ReturnType<typeof it_>[]) => ({
    hours,
    items,
    count: 9,
    bytes: 9,
    bytes_text: '',
    total_bytes: 9,
    total_text: '',
  })

  it('leaves protected items out and keeps a running total', () => {
    const f: Forecast = {
      windows: [
        win(1, [it_('/a', 2e9), it_('/b', 5e9, true)]),
        win(6, [it_('/c', 1e9, false, true)]),
        win(24, [it_('/d', 0.5e9)]),
      ],
      every_run: [],
      errors: [],
    }
    recountForecast(f)
    expect(f.windows.map((w) => [w.count, w.bytes, w.total_bytes])).toEqual([
      [1, 2e9, 2e9],
      [0, 0, 2e9],
      [1, 0.5e9, 2.5e9],
    ])
    expect(f.windows[2].bytes_text).toBe('500 MB')
    expect(f.windows[2].total_text).toBe('2.5 GB')
  })
})
