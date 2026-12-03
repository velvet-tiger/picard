<script lang="ts">
  // What becomes cleanable over the next week if nothing changes. The data
  // comes with each stored scan (see src-tauri/src/forecast.rs), so this tab
  // never scans itself. It follows the store as the Clean tab does.
  import {
    getLastPreview,
    getProtection,
    onPreviewChanged,
    onIgnoreChanged,
    recountForecast,
    errorText,
    forecastWindowLabel,
    cleanableFromText,
    itemTitle,
    shortPath,
    tildePath,
    TASK_LABELS,
    type ForecastItem,
    type VolumePreview,
  } from './api'

  let volumes = $state<VolumePreview[]>([])
  let loaded = $state(false)
  let error = $state<string | null>(null)
  // Kept apart from `error`, so a later successful check clears only its own
  // failure and never hides a failed load.
  let protectionError = $state<string | null>(null)
  // Whether each window's list is shown, keyed by "mount\u0000hours".
  let open = $state<Record<string, boolean>>({})
  // Counts loads, so a slow reply cannot overwrite a newer one.
  let loads = 0

  const key = (mount: string, hours: number) => `${mount}\u0000${hours}`

  /**
   * Shows the stored scans, then checks them against the ignore list, which
   * may have changed since they were stored.
   */
  async function load() {
    const call = ++loads
    try {
      const found = await getLastPreview()
      if (call !== loads) return
      volumes = found
      error = null
      await refreshProtection()
    } catch (e) {
      if (call === loads) error = errorText(e)
    } finally {
      if (call === loads) loaded = true
    }
  }

  let refreshCalls = 0

  /**
   * Asks the backend how the ignore list protects every listed item, as the
   * Clean tab does, and counts the windows again. Cheap: no scan runs. A
   * failure shows in `protectionError` until the next check succeeds.
   */
  async function refreshProtection() {
    const items = volumes.flatMap((v) => [
      ...v.forecast.windows.flatMap((w) => w.items),
      ...v.forecast.every_run,
    ])
    const call = ++refreshCalls
    if (items.length === 0) {
      protectionError = null
      return
    }
    try {
      const found = await getProtection(items.map((i) => i.path))
      // Only the newest reply read the config after every change before it.
      if (call !== refreshCalls) return
      if (found.length !== items.length) {
        throw new Error(`get_protection returned ${found.length} answers for ${items.length} items`)
      }
      items.forEach((item, n) => {
        item.ignored = found[n] === 'ignored'
        item.holds_ignored = found[n] === 'holds_ignored'
      })
      for (const v of volumes) recountForecast(v.forecast)
      protectionError = null
    } catch (e) {
      if (call === refreshCalls) protectionError = errorText(e)
    }
  }

  /** "14:02" for a scan today, "21 Oct, 14:02" for an older one. */
  function scannedText(time: string): string {
    const when = new Date(time)
    const clock = when.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
    if (when.toDateString() === new Date().toDateString()) return clock
    const day = when.toLocaleDateString(undefined, { day: 'numeric', month: 'short' })
    return `${day}, ${clock}`
  }

  /** What a row says beside its name. Ignored items never become cleanable. */
  function itemNote(i: ForecastItem): string {
    if (i.ignored) return 'ignored, never cleaned'
    if (i.holds_ignored) return 'holds an ignored folder, never cleaned'
    if (i.eligible_at === null) return TASK_LABELS[i.task] ?? i.task
    return `from ${cleanableFromText(i.eligible_at, new Date())}`
  }

  const isProtected = (i: ForecastItem) => i.ignored || i.holds_ignored

  // A Scan on the Clean tab, a notification's estimate or a background clean
  // changes the store.
  $effect(() => {
    const unlisten = onPreviewChanged(load)
    return () => {
      unlisten.then((stop) => stop())
    }
  })

  // An Ignore or Unignore on the Clean or Settings tab changes what counts.
  $effect(() =>
    onIgnoreChanged(() => {
      void refreshProtection()
    }),
  )

  load()
</script>

<main class="upcoming">
  <header class="head">
    <h1>Upcoming</h1>
    <p class="note">
      What becomes cleanable over the next week, from the last scan, if nothing changes. Picard
      only cleans when a drive is low, on the daily scan, or when you press Clean.
    </p>
  </header>

  {#if error}
    <p class="error alert">{error}</p>
  {/if}
  {#if protectionError}
    <p class="error alert">{protectionError}</p>
  {/if}

  {#if loaded && volumes.length === 0 && !error}
    <p class="empty">No current scan. Press Scan on the Clean tab, then come back here.</p>
  {/if}

  {#each volumes as v, vi (v.mount)}
    {@const windows = v.forecast.windows}
    <section class="volume" aria-labelledby="upcoming-volume-{vi}">
      <div class="volume-head">
        <h2 id="upcoming-volume-{vi}">{v.name}</h2>
        <span class="spacer"></span>
        <span class="muted">Measured from the scan at {scannedText(v.scanned_at)}</span>
      </div>

      {#each v.forecast.errors as e}
        <p class="error">Could not forecast {TASK_LABELS[e.task] ?? e.task}: {e.error}</p>
      {/each}

      <!-- Column names for sighted readers. Each figure also has its own hidden name. -->
      <div class="window col-heads" aria-hidden="true">
        <span></span>
        <span>Becomes cleanable</span>
        <span class="num">New items</span>
        <span class="num">New size</span>
        <span class="num">Running total</span>
      </div>
      <ul class="windows" aria-label="{v.name} upcoming">
        {#each windows as w, wi (w.hours)}
          {@const k = key(v.mount, w.hours)}
          {@const label = forecastWindowLabel(wi === 0 ? 0 : windows[wi - 1].hours, w.hours)}
          {@const listId = `upcoming-${vi}-${wi}`}
          <li>
            <div class="window">
              <button
                class="toggle"
                aria-expanded={open[k] ?? false}
                aria-controls={listId}
                aria-label="{label} list"
                disabled={w.items.length === 0}
                onclick={() => (open[k] = !open[k])}
                ><svg class="chevron" class:open={open[k]} viewBox="0 0 16 16" aria-hidden="true"
                  ><path d="M6 3l5 5-5 5" /></svg
                ></button
              >
              <h3 class="label">{label}</h3>
              <dl class="figures">
                <div>
                  <dt class="sr-only">New items</dt>
                  <dd class="num">{w.count}</dd>
                </div>
                <div>
                  <dt class="sr-only">New size</dt>
                  <dd class="num size">{w.count > 0 ? w.bytes_text : '–'}</dd>
                </div>
                <div>
                  <dt class="sr-only">Running total</dt>
                  <dd class="num size total">{w.total_text}</dd>
                </div>
              </dl>
            </div>
            <div id={listId} class="items" hidden={!open[k]}>
              <ul>
                {#each w.items as i}
                  <li class="item" class:excluded={isProtected(i)} title={tildePath(i.path)}>
                    <span class="text">
                      <span class="title">{itemTitle(i.task, i.path)}</span>
                      <span class="reason">{itemNote(i)}</span>
                      <span class="path">{shortPath(i.path)}</span>
                    </span>
                    <span class="size">{i.size_text}</span>
                  </li>
                {/each}
              </ul>
            </div>
          </li>
        {/each}
      </ul>

      {#if v.forecast.every_run.length > 0}
        <section class="every-run" aria-label="Included in every clean">
          <h3>Included in every clean</h3>
          <p class="note">
            These have no age rule, so every clean includes them. The Clean tab lists them too.
          </p>
          <ul>
            {#each v.forecast.every_run as i}
              <li class="item" class:excluded={isProtected(i)} title={tildePath(i.path)}>
                <span class="text">
                  <span class="title">{itemTitle(i.task, i.path)}</span>
                  <span class="reason">{itemNote(i)}</span>
                </span>
                <span class="size">{i.size_text}</span>
              </li>
            {/each}
          </ul>
        </section>
      {/if}
    </section>
  {/each}
</main>

<style>
  .upcoming {
    display: grid;
    gap: var(--space-lg);
    align-content: start;
    --toggle-size: var(--space-lg);
  }
  .head {
    display: grid;
    gap: var(--space-xs);
  }
  .note {
    color: var(--color-muted);
    font-size: var(--text-sm);
  }
  .alert {
    padding: var(--space-sm) var(--space-md);
    background: var(--color-paper-2);
    border-left: 2px solid var(--color-error);
    font-weight: 500;
  }
  .empty {
    padding-top: var(--space-sm);
    border-top: var(--rule-hair) solid var(--color-rule);
    color: var(--color-ink-2);
  }

  .volume {
    display: grid;
    gap: var(--space-md);
  }
  .volume-head {
    display: flex;
    align-items: baseline;
    gap: var(--space-xs);
    padding-top: var(--space-sm);
    border-top: var(--rule-hair) solid var(--color-rule);
    font-size: var(--text-sm);
  }
  .volume-head h2 {
    font-size: var(--text-lg);
  }

  /* chevron | window | new items | new size | running total */
  .window {
    display: grid;
    grid-template-columns: var(--toggle-size) minmax(0, 1fr) 72px 80px 96px;
    align-items: center;
    column-gap: var(--space-xs);
    padding: var(--space-2xs) 0;
    border-top: var(--rule-hair) solid var(--color-rule);
  }
  .col-heads {
    color: var(--color-muted);
    font-size: var(--text-xs);
    font-weight: 500;
    border-top: 0;
  }
  .label {
    font-size: inherit;
    font-weight: 500;
  }
  /* The figures sit in the row's own grid columns. */
  .figures,
  .figures div {
    display: contents;
  }
  .figures dd {
    margin: 0;
  }
  /* Named for screen readers, hidden on screen: the column heads show it. */
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  .num {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    text-align: right;
    white-space: nowrap;
  }
  .col-heads .num {
    font-family: inherit;
  }
  .total {
    color: var(--color-ink-2);
  }

  /* Above the 24px minimum target WCAG 2.2 (2.5.8) allows. */
  .toggle {
    width: var(--toggle-size);
    height: var(--toggle-size);
    min-height: 0;
    padding: 0;
    border: none;
    color: var(--color-muted);
  }
  .toggle:hover {
    background: none;
    color: var(--color-ink);
  }
  .toggle:active {
    transform: none;
    color: var(--color-ink-2);
  }
  .toggle:disabled {
    background: none;
    opacity: 0.35;
  }
  .chevron {
    display: block;
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: square;
    transition: transform var(--dur-short) var(--ease-in-out);
  }
  .chevron.open {
    transform: rotate(90deg);
  }

  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .items {
    padding: 0 0 var(--space-xs) calc(var(--toggle-size) + var(--space-xs));
  }
  .items li + li,
  .every-run li + li {
    border-top: var(--rule-hair) solid var(--color-rule-2);
  }
  /* name, when and path | size */
  .item {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 80px;
    align-items: center;
    column-gap: var(--space-sm);
    min-height: 24px;
    padding: var(--space-3xs) 0;
  }
  .item.excluded {
    opacity: 0.55;
  }
  .text {
    display: flex;
    align-items: baseline;
    gap: var(--space-xs);
    min-width: 0;
  }
  .title {
    flex: 0 0 auto;
    max-width: 65%;
    min-width: 0;
    font-weight: 500;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .reason {
    flex: 0 1 auto;
    min-width: 0;
    color: var(--color-muted);
    font-size: var(--text-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .text .path {
    flex: 1 1 0;
    min-width: 0;
    color: var(--color-muted);
    font-size: var(--text-xs);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .size {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    text-align: right;
    white-space: nowrap;
  }

  .every-run {
    display: grid;
    gap: var(--space-xs);
  }
  .every-run h3 {
    font-size: var(--text-md);
  }

  /* Narrow windows: a row's path moves to its tooltip. */
  @media (max-width: 40rem) {
    .text .path {
      display: none;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .chevron {
      transition: none;
    }
  }
</style>
