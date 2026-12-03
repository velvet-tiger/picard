import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
// The Tauri mock does not deliver `emitTo('main', …)` to a window's listener,
// so these tests send the global event. The Rust side targets the window.
import { emit } from '@tauri-apps/api/event'
import { mockWindows } from '@tauri-apps/api/mocks'
import { afterEach, describe, expect, it } from 'vitest'
import Upcoming from './Upcoming.svelte'
import {
  notifyIgnoreChanged,
  type ForecastItem,
  type ForecastWindow,
  type Protection,
  type VolumePreview,
} from './api'
import { fakeBackend, type Handler } from './fake-backend'

const SOON = '/Users/a/w/shop/web/node_modules'
const LATER = '/Users/a/w/api/core/target'
const KEPT = '/Users/a/w/blog/site/node_modules'

const item = (path: string, bytes: number, extra: Partial<ForecastItem> = {}): ForecastItem => ({
  task: 'node_modules',
  path,
  bytes,
  size_text: `${bytes / 1e9} GB`,
  reason: 'untouched for 30 days',
  eligible_at: '2026-10-22T09:30:00Z',
  ignored: false,
  holds_ignored: false,
  ...extra,
})

const window = (hours: number, items: ForecastItem[], texts: Partial<ForecastWindow>): ForecastWindow => ({
  hours,
  items,
  count: 0,
  bytes: 0,
  bytes_text: '0 B',
  total_bytes: 0,
  total_text: '0 B',
  ...texts,
})

/**
 * One volume. SOON and the ignored KEPT fall in the first hour, LATER in the
 * last window, and the uv cache is due on every clean.
 */
function volumes(): VolumePreview[] {
  return [
    {
      name: 'Macintosh HD',
      mount: '/',
      free_text: '12 GB free',
      total_bytes: 0,
      total_text: '',
      scanned_at: '2026-10-22T09:00:00Z',
      tasks: [],
      forecast: {
        windows: [
          window(1, [item(SOON, 2e9), item(KEPT, 5e9, { ignored: true })], {
            count: 1,
            bytes: 2e9,
            bytes_text: '2.0 GB',
            total_bytes: 2e9,
            total_text: '2.0 GB',
          }),
          window(6, [], { total_bytes: 2e9, total_text: '2.0 GB' }),
          window(24, [], { total_bytes: 2e9, total_text: '2.0 GB' }),
          window(
            168,
            [item(LATER, 1e9, { task: 'cargo_clean', eligible_at: '2026-10-25T09:00:00Z' })],
            { count: 1, bytes: 1e9, bytes_text: '1.0 GB', total_bytes: 3e9, total_text: '3.0 GB' },
          ),
        ],
        every_run: [
          item('uv cache', 0, { task: 'tool_caches', eligible_at: null, size_text: 'up to 2.6 GB' }),
        ],
        errors: [{ task: 'git_worktrees', error: 'lsof broke' }],
      },
    },
  ]
}

/** KEPT is ignored, and so is anything in `alsoIgnored`. */
const protection =
  (alsoIgnored: string[] = []) =>
  (args: Record<string, unknown>): Protection[] =>
    (args.paths as string[]).map((p) => (p === KEPT || alsoIgnored.includes(p) ? 'ignored' : null))

function backend(handlers: Record<string, Handler> = {}) {
  mockWindows('main')
  return fakeBackend({
    get_last_preview: () => volumes(),
    get_protection: protection(),
    ...handlers,
  })
}

const settle = () => new Promise((r) => setTimeout(r, 0))

/** New items, new size and running total of the window named `label`. */
function row(label: string): string[] {
  const heading = screen.getByRole('heading', { name: label })
  return within(heading.parentElement!)
    .getAllByRole('definition')
    .map((d) => d.textContent!.replace(/\s+/g, ' ').trim())
}

describe('Upcoming', () => {
  afterEach(async () => {
    cleanup()
    await settle()
  })

  it('points to the Clean tab when no scan has run', async () => {
    const { sent } = backend({ get_last_preview: () => [] })
    render(Upcoming)
    expect(
      await screen.findByText('No current scan. Press Scan on the Clean tab, then come back here.'),
    ).toBeInTheDocument()
    expect(sent('get_last_preview')).toHaveLength(1)
  })

  it('shows four windows per drive with new items, new size and running total', async () => {
    backend()
    render(Upcoming)
    await screen.findByText('Macintosh HD')
    expect(row('Within 1 hour')).toEqual(['1', '2.0 GB', '2.0 GB'])
    expect(row('1 to 6 hours')).toEqual(['0', '–', '2.0 GB'])
    expect(row('6 to 24 hours')).toEqual(['0', '–', '2.0 GB'])
    expect(row('1 to 7 days')).toEqual(['1', '1.0 GB', '3.0 GB'])
  })

  it('says the forecast assumes nothing changes and that it does not clean', async () => {
    backend()
    render(Upcoming)
    const note = await screen.findByText(/if nothing changes/)
    expect(note).toHaveTextContent(
      'only cleans when a drive is low, on the daily scan, or when you press Clean',
    )
    expect(document.body).not.toHaveTextContent(/will be cleaned/i)
  })

  it('opens a window to list its items, with ignored ones marked', async () => {
    backend()
    render(Upcoming)
    await screen.findByText('Macintosh HD')
    const toggle = screen.getByRole('button', { name: 'Within 1 hour list' })
    expect(toggle).toHaveAttribute('aria-expanded', 'false')
    expect(screen.getByText('shop/web')).not.toBeVisible()

    await fireEvent.click(toggle)
    expect(toggle).toHaveAttribute('aria-expanded', 'true')
    expect(screen.getByText('shop/web')).toBeVisible()
    const list = document.getElementById('upcoming-0-0')!
    expect(within(list).getByText(/^from /)).toBeInTheDocument()
    expect(screen.getByText('ignored, never cleaned')).toBeInTheDocument()
  })

  it('cannot open a window with nothing in it', async () => {
    backend()
    render(Upcoming)
    await screen.findByText('Macintosh HD')
    expect(screen.getByRole('button', { name: '1 to 6 hours list' })).toBeDisabled()
  })

  it('names each figure for screen readers', async () => {
    backend()
    render(Upcoming)
    await screen.findByText('Macintosh HD')
    const heading = screen.getByRole('heading', { name: 'Within 1 hour' })
    const names = within(heading.parentElement!)
      .getAllByRole('term')
      .map((t) => t.textContent)
    expect(names).toEqual(['New items', 'New size', 'Running total'])
  })

  it('counts again when a folder is ignored on another tab', async () => {
    let ignored: string[] = []
    backend({ get_protection: (args) => protection(ignored)(args) })
    render(Upcoming)
    await screen.findByText('Macintosh HD')
    expect(row('Within 1 hour')).toEqual(['1', '2.0 GB', '2.0 GB'])

    ignored = [SOON]
    notifyIgnoreChanged({ path: SOON, ignored: true, source: 'clean' })
    await waitFor(() => expect(row('Within 1 hour')).toEqual(['0', '–', '0 MB']))
    expect(row('1 to 7 days')).toEqual(['1', '1.0 GB', '1.0 GB'])
  })

  it('clears a failed ignore check once a later one succeeds', async () => {
    let broken = false
    backend({
      get_protection: (args) => {
        if (broken) throw 'config is unreadable'
        return protection()(args)
      },
    })
    render(Upcoming)
    await screen.findByText('Macintosh HD')

    broken = true
    notifyIgnoreChanged({ path: SOON, ignored: true, source: 'clean' })
    expect(await screen.findByText('config is unreadable')).toBeInTheDocument()

    broken = false
    notifyIgnoreChanged({ path: SOON, ignored: false, source: 'clean' })
    await waitFor(() => expect(screen.queryByText('config is unreadable')).not.toBeInTheDocument())
  })

  it('checks a stored scan against the ignore list when it loads', async () => {
    backend({ get_protection: protection([LATER]) })
    render(Upcoming)
    await screen.findByText('Macintosh HD')
    await waitFor(() => expect(row('1 to 7 days')).toEqual(['0', '–', '2.0 GB']))
  })

  it('marks an ignored item in the every-clean list', async () => {
    backend({ get_protection: protection(['uv cache']) })
    render(Upcoming)
    const section = await screen.findByRole('region', { name: 'Included in every clean' })
    await waitFor(() =>
      expect(within(section).getByText('ignored, never cleaned')).toBeInTheDocument(),
    )
  })

  it('lists items due on every clean apart, and reports a failed forecast', async () => {
    backend()
    render(Upcoming)
    const section = await screen.findByRole('region', { name: 'Included in every clean' })
    expect(within(section).getByText('uv cache')).toBeInTheDocument()
    expect(within(section).getByText('Tool caches')).toBeInTheDocument()
    expect(within(section).getByText('up to 2.6 GB')).toBeInTheDocument()
    expect(screen.getByText('Could not forecast Git worktrees: lsof broke')).toBeInTheDocument()
  })

  it('reloads when the stored scan changes', async () => {
    let stored: VolumePreview[] = []
    const { sent } = backend({ get_last_preview: () => stored })
    render(Upcoming)
    await screen.findByText(/No current scan/)
    stored = volumes()
    await emit('preview-changed')
    expect(await screen.findByText('Macintosh HD')).toBeInTheDocument()
    expect(sent('get_last_preview')).toHaveLength(2)
    expect(screen.queryByText(/No current scan/)).not.toBeInTheDocument()
  })

  it('shows an error when the stored scan cannot be read', async () => {
    backend({
      get_last_preview: () => {
        throw 'store is busy'
      },
    })
    render(Upcoming)
    expect(await screen.findByText('store is busy')).toBeInTheDocument()
    expect(screen.queryByText(/No current scan/)).not.toBeInTheDocument()
  })
})
