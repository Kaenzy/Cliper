<script lang="ts">
  import { ArrowUpRight, Clapperboard, Copy, FolderOpen, Pencil, Play, Search, Star, Trash2, X } from '@lucide/svelte'
  import { api, type Clip } from '../lib/api'
  import { day, length, size } from '../lib/format'
  import { app, attempt, label, remove, star } from '../lib/store.svelte'
  import ExportList from './ExportList.svelte'
  import Notices from '../ui/Notices.svelte'
  import Popup from '../ui/Popup.svelte'
  import Status from '../ui/Status.svelte'
  import Tile from './Tile.svelte'

  let { favourites }: { favourites: boolean } = $props()

  const orders = {
    newest: { name: 'Newest', by: (a: Clip, b: Clip) => b.made - a.made || b.id - a.id },
    oldest: { name: 'Oldest', by: (a: Clip, b: Clip) => a.made - b.made || a.id - b.id },
    longest: { name: 'Longest', by: (a: Clip, b: Clip) => b.seconds - a.seconds },
    biggest: { name: 'Biggest', by: (a: Clip, b: Clip) => b.bytes - a.bytes },
  }

  let search = $state('')
  let game = $state('')
  let order = $state<keyof typeof orders>('newest')
  let selected = $state<number[]>([])
  let last = -1
  let renaming = $state<Clip | null>(null)
  let menu = $state<{ x: number; y: number; clip: Clip } | null>(null)
  let searchBox = $state<HTMLInputElement>()

  const all = $derived(favourites ? app.clips.filter((c) => c.favourite) : app.clips)
  const games = $derived([...new Set(all.map((c) => c.game).filter(Boolean))].sort((a, b) => a.localeCompare(b)))
  const clips = $derived.by(() => {
    const words = search.toLowerCase().split(/\s+/).filter(Boolean)
    const fits = (c: Clip) => (!game || c.game === game) && words.every((w) => `${c.title} ${c.game}`.toLowerCase().includes(w))
    return all.filter(fits).sort(orders[order].by)
  })
  const chosen = $derived(clips.filter((c) => selected.includes(c.id)))
  const dated = $derived(order === 'newest' || order === 'oldest')

  // Only the rows on screen exist, so a thousand clips are as quick as ten.
  const GAP = 18
  const TEXT = 62
  const HEAD = 42
  let width = $state(0)
  let height = $state(0)
  let scroll = $state(0)
  const columns = $derived(Math.max(2, Math.floor((width + GAP) / (236 + GAP))))
  const rowHeight = $derived(((width - GAP * (columns - 1)) / columns) * (9 / 16) + TEXT)
  // Changes only at midnight, unlike the time itself.
  const today = $derived(new Date(app.now).setHours(0, 0, 0, 0))
  type Row = { top: number; key: string; day?: string; clips?: Clip[] }
  const layout = $derived.by(() => {
    const rows: Row[] = []
    let top = 0
    let current = ''
    let line: Clip[] = []
    const flush = () => {
      for (let i = 0; i < line.length; i += columns) {
        // Named after its place, so that a new clip moves one tile per row instead of replacing all.
        rows.push({ top, key: `${current}${i / columns}`, clips: line.slice(i, i + columns) })
        top += rowHeight
      }
      line = []
    }
    for (const c of clips) {
      const d = dated ? day(c.made, today) : ''
      if (d !== current) {
        flush()
        current = d
        rows.push({ top, key: `d${d}`, day: d })
        top += HEAD
      }
      line.push(c)
    }
    flush()
    return { rows, height: top }
  })
  const visible = $derived(layout.rows.filter((r) => r.top + rowHeight > scroll - 300 && r.top < scroll + height + 300))

  function select(clip: Clip, e: MouseEvent) {
    const at = clips.indexOf(clip)
    if (e.shiftKey && last >= 0) {
      const range = clips.slice(Math.min(at, last), Math.max(at, last) + 1).map((c) => c.id)
      selected = [...new Set([...selected, ...range])]
    } else {
      selected = selected.includes(clip.id) ? selected.filter((i) => i !== clip.id) : [...selected, clip.id]
    }
    last = at
  }

  async function removeAll(list: Clip[]) {
    if (list.length && (await remove(list))) selected = []
  }

  const copy = (list: Clip[]) =>
    attempt(() => api.copyFiles({ ids: list.map((c) => c.id) }), list.length > 1 ? `${list.length} files copied. Paste them with Ctrl+V.` : 'File copied. Paste it with Ctrl+V.')

  function keys(e: KeyboardEvent) {
    if (document.querySelector('dialog[open]')) return
    const typing = e.target instanceof HTMLInputElement
    if (e.key === 'Escape') {
      if (menu) menu = null
      else if (typing) (e.target as HTMLElement).blur()
      else selected = []
    } else if (e.ctrlKey && e.key === 'f') {
      e.preventDefault()
      searchBox?.focus()
    } else if (typing) return
    else if (e.ctrlKey && e.key === 'a') {
      e.preventDefault()
      selected = clips.map((c) => c.id)
    } else if (e.ctrlKey && e.key === 'c' && chosen.length) copy(chosen)
    else if (e.key === 'Delete') removeAll(chosen)
  }

  function showMenu(clip: Clip, e: MouseEvent) {
    menu = { x: Math.min(e.clientX, innerWidth - 240), y: Math.min(e.clientY, innerHeight - 260), clip }
  }

  async function rename(e: SubmitEvent) {
    e.preventDefault()
    const title = String(new FormData(e.target as HTMLFormElement).get('title'))
    const clip = renaming!
    renaming = null
    if (title.trim() !== clip.title) attempt(async () => { app.clips = await api.rename(clip.id, title) })
  }
</script>

<svelte:window onkeydown={keys} onpointerdown={(e) => menu && !(e.target as HTMLElement).closest('.context') && (menu = null)} onblur={() => (menu = null)} />

<div class="page">
  <header data-tauri-drag-region>
    <label class="search">
      <Search size={15} color="var(--faint)" />
      <input class="field" bind:this={searchBox} bind:value={search} placeholder="Search clips" spellcheck="false" />
    </label>
    {#if games.length > 1 || game}
      <select class="field game" bind:value={game} aria-label="Game">
        <option value="">All games</option>
        {#each games as g (g)}<option>{g}</option>{/each}
      </select>
    {/if}
    <select class="field" bind:value={order} aria-label="Sort">
      {#each Object.entries(orders) as [id, o] (id)}<option value={id}>{o.name}</option>{/each}
    </select>
    <div class="gap" data-tauri-drag-region></div>
    <Status />
  </header>

  <Notices />

  <div class="scroll" bind:clientHeight={height} onscroll={(e) => (scroll = e.currentTarget.scrollTop)}>
    <div class="grid" bind:clientWidth={width} style:height="{layout.height + (chosen.length ? 80 : 24)}px">
      {#each visible as row (row.key)}
        {#if row.clips}
          <div class="row" style:transform="translateY({row.top}px)" style:grid-template-columns="repeat({columns}, minmax(0, 1fr))">
            {#each row.clips as clip (clip.id)}
              <Tile
                {clip}
                {dated}
                selected={selected.includes(clip.id)}
                selecting={selected.length > 0}
                open={() => (app.open = clip.id)}
                select={(e) => select(clip, e)}
                menu={(e) => showMenu(clip, e)}
                drag={() => attempt(() => api.drag({ ids: selected.includes(clip.id) ? selected : [clip.id] }))}
              />
            {/each}
          </div>
        {:else}
          <h2 class="row" style:transform="translateY({row.top}px)">{row.day}</h2>
        {/if}
      {/each}
    </div>

    {#if !clips.length}
      <div class="empty">
        {#if all.length}
          <Search size={30} strokeWidth={1.4} />
          <h2>Nothing found</h2>
          <button class="btn" onclick={() => ((search = ''), (game = ''))}>Show all clips</button>
        {:else if favourites}
          <Star size={30} strokeWidth={1.4} />
          <h2>No favourites yet</h2>
          <p class="note">Click the star on a clip to keep it here.</p>
        {:else}
          <Clapperboard size={30} strokeWidth={1.4} />
          <h2>Your clips will show up here</h2>
          <p class="note">Start a game. When something good happens, press <b>{app.settings.saveKey || 'your hotkey'}</b> and Cliper saves the last {length(app.settings.bufferSecs)}.</p>
        {/if}
      </div>
    {/if}
  </div>

  {#if chosen.length}
    <div class="bar">
      <button class="icon" aria-label="Clear selection" onclick={() => (selected = [])}><X size={16} /></button>
      <span>{chosen.length} selected<small>{size(chosen.reduce((s, c) => s + c.bytes, 0))}</small></span>
      <button class="btn quiet" onclick={() => star(chosen)}><Star size={15} /> Favourite</button>
      <button class="btn quiet" onclick={() => copy(chosen)}><Copy size={15} /> Copy</button>
      <Popup side="right" up>
        {#snippet trigger(toggle)}<button class="btn quiet" onclick={toggle}><ArrowUpRight size={15} /> Export</button>{/snippet}
        {#snippet children(close)}<ExportList clips={chosen} edit={null} done={close} />{/snippet}
      </Popup>
      {#if chosen.length === 1}
        <button class="btn quiet" onclick={() => (app.open = chosen[0].id)}><Play size={15} /> Open</button>
      {/if}
      <button class="btn quiet danger" onclick={() => removeAll(chosen)}><Trash2 size={15} /> Delete</button>
    </div>
  {/if}
</div>

{#if menu}
  {const clip = $derived(menu.clip)}
  <!-- The clip belongs to the menu, so the menu closes last. -->
  {const act = (f: () => void) => () => {
    f()
    menu = null
  }}
  <div class="menu context" style:position="fixed" style:left="{menu.x}px" style:top="{menu.y}px">
    <button onclick={act(() => (app.open = clip.id))}><Play size={16} /> Open</button>
    <button onclick={act(() => (renaming = clip))}><Pencil size={16} /> Rename</button>
    <button onclick={act(() => star([clip]))}><Star size={16} /> {clip.favourite ? 'Remove from favourites' : 'Add to favourites'}</button>
    <button onclick={act(() => copy([clip]))}><Copy size={16} /> Copy file</button>
    <button onclick={act(() => attempt(() => api.showInFolder({ ids: [clip.id] })))}><FolderOpen size={16} /> Show in folder</button>
    <button onclick={act(() => removeAll([clip]))}><Trash2 size={16} color="var(--red)" /> Delete</button>
  </div>
{/if}

{#if renaming}
  <dialog
    {@attach (d) => {
      ;(d as HTMLDialogElement).showModal()
      d.querySelector('input')?.select()
    }}
    onclose={() => (renaming = null)}
  >
    <form onsubmit={rename}>
      <h2>Rename clip</h2>
      <input class="field" name="title" value={label(renaming)} spellcheck="false" maxlength="60" aria-label="Name" />
      <footer>
        <button type="button" class="btn" onclick={() => (renaming = null)}>Cancel</button>
        <button class="btn primary">Rename</button>
      </footer>
    </form>
  </dialog>
{/if}

<style>
  .page {
    position: relative;
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  header {
    display: flex;
    flex: none;
    align-items: center;
    gap: 8px;
    height: 72px;
    padding: 14px 24px 0;
    padding-right: 152px;
  }
  .gap {
    flex: 1;
    align-self: stretch;
  }
  .search {
    position: relative;
    width: 240px;
    min-width: 140px;
  }
  .search :global(svg) {
    position: absolute;
    left: 11px;
    top: 9px;
    pointer-events: none;
  }
  .search input {
    width: 100%;
    padding-left: 34px;
  }
  select {
    flex: none;
  }
  /* In a small window, a long name of a game gets shorter before anything else. */
  select.game {
    flex: 0 1 auto;
    min-width: 0;
    max-width: 180px;
    text-overflow: ellipsis;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    padding: 6px 12px 0 24px;
    overflow: hidden scroll;
  }
  .grid {
    position: relative;
  }
  .row {
    position: absolute;
    left: 0;
    right: 0;
  }
  div.row {
    display: grid;
    gap: 18px;
  }
  h2.row {
    padding-top: 6px;
  }
  .empty {
    display: grid;
    justify-items: center;
    gap: 10px;
    max-width: 340px;
    margin: 16vh auto 0;
    color: var(--faint);
    text-align: center;
  }
  .empty h2 {
    margin-top: 6px;
    color: var(--text);
  }
  .empty b {
    color: var(--text);
    font-weight: 500;
  }
  .bar {
    position: absolute;
    left: 50%;
    bottom: 20px;
    display: flex;
    align-items: center;
    gap: 2px;
    height: 48px;
    padding: 0 8px;
    border: 1px solid var(--line-strong);
    border-radius: 12px;
    background: var(--raised);
    box-shadow: var(--shadow);
    transform: translateX(-50%);
    animation: rise var(--fast);
  }
  .bar span {
    padding: 0 14px 0 6px;
    font-weight: 500;
    white-space: nowrap;
  }
  .bar small {
    margin-left: 8px;
    color: var(--faint);
    font-size: var(--small);
    font-weight: 400;
  }
  .bar .btn {
    padding: 0 11px;
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translate(-50%, 8px);
    }
  }
  dialog {
    margin: auto;
    padding: 20px;
    width: 400px;
    border: 1px solid var(--line-strong);
    border-radius: 14px;
    background: var(--raised);
    color: var(--text);
    box-shadow: var(--shadow);
    animation: appear var(--fast);
  }
  dialog::backdrop {
    background: #00000080;
  }
  dialog .field {
    width: 100%;
    margin-top: 14px;
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 20px;
  }
</style>
