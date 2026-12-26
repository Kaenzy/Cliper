<script lang="ts">
  import { Clapperboard, Link, Settings, Star } from '@lucide/svelte'
  import { size } from '../lib/format'
  import { app, type View } from '../lib/store.svelte'
  import Activity from './Activity.svelte'
  import Logo from './Logo.svelte'

  const items: { view: View; label: string; icon: typeof Star; count: () => number }[] = [
    { view: 'clips', label: 'Clips', icon: Clapperboard, count: () => app.clips.length },
    { view: 'favourites', label: 'Favourites', icon: Star, count: () => app.clips.filter((c) => c.favourite).length },
    { view: 'uploads', label: 'Uploads', icon: Link, count: () => app.uploads.length },
    { view: 'settings', label: 'Settings', icon: Settings, count: () => 0 },
  ]
  const used = $derived(app.clips.reduce((sum, c) => sum + c.bytes, 0))
</script>

<aside>
  <div class="brand" data-tauri-drag-region><Logo size={21} /> Cliper</div>
  <nav>
    {#each items as { view, label, icon: Icon, count } (view)}
      <button class={{ on: app.view === view }} aria-current={app.view === view ? 'page' : undefined} onclick={() => (app.view = view)}>
        <Icon size={17} strokeWidth={1.8} />
        {label}
        {#if count()}<span>{count()}</span>{/if}
      </button>
    {/each}
  </nav>
  <div class="rest" data-tauri-drag-region></div>
  <Activity />
  {#if used}<p class="small">{size(used)} of clips</p>{/if}
</aside>

<style>
  aside {
    display: flex;
    flex-direction: column;
    height: 100vh;
    padding: 0 10px 14px;
    border-right: 1px solid var(--line);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 9px;
    height: 60px;
    padding: 0 10px;
    font-size: var(--large);
    font-weight: 600;
    letter-spacing: -0.01em;
  }
  .brand :global(svg) {
    pointer-events: none;
  }
  nav {
    display: grid;
    gap: 2px;
  }
  nav button {
    display: flex;
    align-items: center;
    gap: 11px;
    height: 36px;
    padding: 0 10px;
    border-radius: 8px;
    color: var(--muted);
    font-weight: 500;
    transition: background var(--fast), color var(--fast);
  }
  nav button:hover {
    color: var(--text);
  }
  nav .on {
    background: var(--raised);
    color: var(--text);
  }
  :global([data-theme='light']) nav .on {
    background: #00000010;
  }
  nav .on :global(svg) {
    color: var(--accent-text);
  }
  span {
    margin-left: auto;
    color: var(--faint);
    font-size: var(--small);
    font-weight: 400;
  }
  .rest {
    flex: 1;
  }
  p {
    padding: 0 10px;
    color: var(--faint);
  }
</style>
