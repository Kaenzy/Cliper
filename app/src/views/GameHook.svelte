<!-- Recording games directly, as a part of the settings. Belongs to crates/game-hook. -->
<script lang="ts">
  import { FolderOpen, Plus, X } from '@lucide/svelte'
  import { invoke } from '@tauri-apps/api/core'
  import { onMount } from 'svelte'
  import type { HookGame } from '../lib/api'
  import { app, ask, change, fail } from '../lib/store.svelte'
  import Popup from '../ui/Popup.svelte'
  import Row from '../ui/Row.svelte'
  import Switch from '../ui/Switch.svelte'

  type Candidate = { game: HookGame; detail: string; cautions: string[] }
  type Trouble = { name: string; why: string; ask: boolean }

  const s = $derived(app.settings)
  const games = $derived(s.hookGames ?? [])
  let text = $state('')
  let found = $state<Candidate[]>([])
  let open = $state<Candidate[]>([])
  let troubles = $state<Trouble[]>([])
  let restart = $state(false)

  async function look() {
    try {
      ;[troubles, restart] = await Promise.all([invoke<Trouble[]>('hook_troubles'), invoke<boolean>('hook_needs_restart')])
    } catch {
      // Asked again in a moment.
    }
  }
  onMount(() => {
    look()
    const timer = setInterval(look, 3000)
    return () => clearInterval(timer)
  })

  async function turn(on: boolean) {
    const yes =
      !on ||
      (await ask({
        title: 'Record games directly?',
        text: 'Cliper then puts a small part of itself into the games you include. Games can crash from it, and online games with an anti-cheat can ban your account. It only happens in games you include yourself.',
        action: 'Turn on',
        danger: true,
        final: true,
      }))
    if (yes) change({ hook: on })
  }

  async function search() {
    const wanted = text
    const list = await invoke<Candidate[]>('hook_search', { text: wanted }).catch(fail)
    // An older answer may arrive after a newer one.
    if (list && wanted === text) found = list
  }

  function start() {
    text = ''
    found = []
    invoke<Candidate[]>('hook_running').then((l) => (open = l)).catch(fail)
  }

  const same = (a: HookGame, b: HookGame) => a.name === b.name && a.programs.join() === b.programs.join() && a.titles.join() === b.titles.join()
  const without = (g: HookGame) => games.filter((h) => !same(h, g))

  async function include(c: Candidate) {
    const yes = !c.cautions.length || (await ask({ title: `Include ${c.game.name} anyway?`, text: c.cautions.join(' '), action: 'Include', danger: true, final: true }))
    if (yes) change({ hookGames: [...without(c.game), c.game] })
  }

  async function pick() {
    const c = await invoke<Candidate | null>('hook_file').catch(fail)
    if (c) include(c)
  }

  async function confirm(g: HookGame) {
    const yes = await ask({
      title: `Record ${g.name} directly?`,
      text: 'Files of an anti-cheat were found next to this game. A hook can get your account banned there. Without it, Cliper records the game the normal way.',
      action: 'Record directly',
      danger: true,
      final: true,
    })
    if (yes) change({ hookGames: games.map((h) => (same(h, g) ? { ...h, antiCheat: true } : h)) })
  }

  const trouble = (g: HookGame) => troubles.find((t) => t.name === g.name)
  const about = (g: HookGame) => (trouble(g) ? `Recorded the normal way. ${trouble(g)!.why}.` : g.programs.join(', '))

  const shown = $derived((text.trim() ? found : open).filter((c) => !games.some((h) => same(h, c.game))))
</script>

<Row title="Record games directly" text="An experiment for computers where recording costs too many frames. Only works for the games you include, and so far only for 64-bit games with OpenGL, such as Minecraft Java.">
  <Switch label="Record games directly" on={s.hook === true} change={turn} />
</Row>
{#if s.hook}
  {#if restart}
    <Row title="Restart Cliper once" text="So that it records on the graphics chip your games run on. Takes a moment. Clips you have not saved yet are lost.">
      <button class="btn primary" onclick={() => invoke('hook_restart').catch(fail)}>Restart</button>
    </Row>
  {/if}
  <Row title="Include a game" text="All other games are recorded the normal way.">
    <button class="icon" aria-label="Choose a program file" title="Choose a program file" onclick={pick}><FolderOpen size={17} /></button>
    <Popup side="right">
      {#snippet trigger(toggle)}
        <button
          class="btn"
          onclick={() => {
            toggle()
            start()
          }}><Plus size={15} /> Include</button
        >
      {/snippet}
      {#snippet children(close)}
        <div class="choose">
          <!-- svelte-ignore a11y_autofocus -->
          <input class="field" autofocus placeholder="Search for a game or program" aria-label="Search for a game or program" bind:value={text} oninput={search} />
          <div class="list">
            {#if !text.trim() && shown.length}<p class="small">Open right now</p>{/if}
            {#each shown as c, i (i)}
              <button
                onclick={() => {
                  close()
                  include(c)
                }}><span class="cut">{c.game.name}</span><kbd class="cut">{c.detail}</kbd></button
              >
            {:else}
              <p class="small">{text.trim() ? 'Nothing found. Start the game and pick it here, or choose its file.' : 'No open programs found.'}</p>
            {/each}
          </div>
        </div>
      {/snippet}
    </Popup>
  </Row>
  {#each games as g, i (i)}
    <Row title={g.name} text={about(g)}>
      {#if trouble(g)?.ask}<button class="btn small" onclick={() => confirm(g)}>Confirm</button>{/if}
      <button class="icon" aria-label="Remove {g.name}" title="Remove" onclick={() => change({ hookGames: without(g) })}><X size={15} /></button>
    </Row>
  {/each}
{/if}

<style>
  .choose {
    width: 380px;
  }
  .choose input {
    width: 100%;
    margin-bottom: 6px;
  }
  .list {
    max-height: 300px;
    overflow: auto;
  }
  .list button {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    height: 34px;
    padding: 0 10px;
    border-radius: 8px;
    text-align: left;
  }
  .list button:hover {
    background: var(--hover);
  }
  .list span {
    flex: 1;
  }
  .list kbd {
    max-width: 150px;
  }
  .list p {
    padding: 8px 10px;
    color: var(--muted);
  }
</style>
