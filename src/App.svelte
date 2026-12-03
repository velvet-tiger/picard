<script lang="ts">
  // One window holds every view as a tab. The URL hash (#/clean or #/settings),
  // set by src-tauri/src/windows.rs, picks the first tab and then tracks the
  // active one. When the window is
  // already open, the menu bar sends a `show-tab` event instead.
  import Preview from './lib/Preview.svelte'
  import Upcoming from './lib/Upcoming.svelte'
  import SettingsView from './lib/Settings.svelte'
  import About from './lib/About.svelte'
  import { applyAppearance, closeWindow, getAppearance, onShowTab } from './lib/api'

  const TABS = [
    { id: 'clean', label: 'Clean' },
    { id: 'upcoming', label: 'Upcoming' },
    { id: 'settings', label: 'Settings' },
    { id: 'about', label: 'About' },
  ] as const
  type TabId = (typeof TABS)[number]['id']

  const isTab = (id: string): id is TabId => TABS.some((t) => t.id === id)

  const initial = window.location.hash.replace('#/', '')
  const firstTab: TabId | null = isTab(initial) ? initial : null
  let active = $state<TabId | null>(firstTab)
  // A tab mounts the first time it is shown and then stays mounted, so
  // switching tabs keeps its state, such as the Clean scan results.
  let opened = $state<Record<TabId, boolean>>({
    clean: firstTab === 'clean',
    upcoming: firstTab === 'upcoming',
    settings: firstTab === 'settings',
    about: firstTab === 'about',
  })
  let settingsView = $state<SettingsView | undefined>()

  // The hash follows the active tab so a page reload (for example the dev
  // server's) reopens the tab the user was on, not the one the window opened on.
  function show(id: TabId) {
    active = id
    opened[id] = true
    history.replaceState(null, '', `#/${id}`)
  }

  // Until this answers, the page follows macOS, which is also the fallback when
  // the config cannot be read. The Settings tab applies later changes on Save.
  getAppearance()
    .then(applyAppearance)
    .catch((err) => console.error('get appearance', err))

  $effect(() => {
    const unlisten = onShowTab((id) => {
      if (isTab(id)) show(id)
      else console.error(`show-tab: unknown tab "${id}"`)
    })
    return () => {
      unlisten.then((stop) => stop())
    }
  })

  // A menu bar app has no Window menu, so ⌘W does nothing unless handled here.
  // Unsaved settings must not be lost from the Clean tab either, so the Settings
  // view decides whether the window may close.
  function onKey(e: KeyboardEvent) {
    if (e.key !== 'Escape' && !(e.metaKey && e.key.toLowerCase() === 'w')) return
    e.preventDefault()
    if (!settingsView) {
      closeWindow().catch((err) => console.error('close window', err))
      return
    }
    if (settingsView.dismissCloseConfirm()) return
    if (settingsView.hasUnsavedChanges()) show('settings')
    settingsView.close()
  }
</script>

<svelte:window onkeydown={onKey} />

{#if active === null}
  <main><p>Unknown view “{initial}”.</p></main>
{:else}
  <div class="tabs" role="tablist" aria-label="Picard" data-tauri-drag-region>
    {#each TABS as t}
      <button
        role="tab"
        id="tab-{t.id}"
        aria-selected={active === t.id}
        aria-controls="panel-{t.id}"
        class:selected={active === t.id}
        onclick={() => show(t.id)}>{t.label}</button
      >
    {/each}
  </div>
  <div class="scroll-area">
    {#if opened.clean}
      <div role="tabpanel" id="panel-clean" aria-labelledby="tab-clean" hidden={active !== 'clean'}>
        <Preview />
      </div>
    {/if}
    {#if opened.upcoming}
      <div
        role="tabpanel"
        id="panel-upcoming"
        aria-labelledby="tab-upcoming"
        hidden={active !== 'upcoming'}
      >
        <Upcoming />
      </div>
    {/if}
    {#if opened.settings}
      <div
        role="tabpanel"
        id="panel-settings"
        aria-labelledby="tab-settings"
        hidden={active !== 'settings'}
      >
        <SettingsView bind:this={settingsView} />
      </div>
    {/if}
    {#if opened.about}
      <div role="tabpanel" id="panel-about" aria-labelledby="tab-about" hidden={active !== 'about'}>
        <About />
      </div>
    {/if}
  </div>
{/if}

<style>
  /* The window has no title strip, so this bar is the top of the window and
     its drag handle. The traffic lights float over its left end:
     windows.rs insets them 20px and they end near 74px, so the tabs start
     clear of them, or at the content's left edge when that is further in.
     Only the .scroll-area below scrolls (see app.css), so the bar never
     moves and the scrollbar starts under it. The hairline runs edge to edge.
     The current tab is ink over a 2px orange rule. */
  .tabs {
    --traffic-lights: 92px;
    flex: none;
    display: flex;
    gap: var(--space-lg);
    padding-inline: max(var(--gutter), calc((100% - var(--container)) / 2 + var(--gutter)));
    padding-left: max(
      var(--traffic-lights),
      calc((100% - var(--container)) / 2 + var(--gutter))
    );
    background: var(--color-paper);
    border-bottom: var(--rule-hair) solid var(--color-rule);
  }
  .tabs button {
    position: relative;
    min-height: 52px;
    padding: 0;
    border: none;
    background: none;
    color: var(--color-muted);
    transition: color var(--dur-short) var(--ease-out);
  }
  .tabs button:hover {
    background: none;
    color: var(--color-ink);
  }
  .tabs button:active {
    transform: none;
    color: var(--color-ink-2);
  }
  .tabs button.selected {
    color: var(--color-ink);
  }
  .tabs button.selected::after {
    content: '';
    position: absolute;
    inset: auto 0 -1px 0;
    height: 2px;
    background: var(--color-accent);
  }
  @media (prefers-reduced-motion: reduce) {
    .tabs button {
      transition: none;
    }
  }
</style>
