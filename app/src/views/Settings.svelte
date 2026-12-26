<script lang="ts">
  import { FolderOpen, Plus, X } from '@lucide/svelte'
  import { api, type Choice, type Program, type Settings } from '../lib/api'
  import { size } from '../lib/format'
  import { app, ask, attempt, change, connect, fail, rate } from '../lib/store.svelte'
  import Choices from '../ui/Choices.svelte'
  import ClipLength from '../ui/ClipLength.svelte'
  import KeyInput from '../ui/KeyInput.svelte'
  import Options from '../ui/Options.svelte'
  import Popup from '../ui/Popup.svelte'
  import Quality from '../ui/Quality.svelte'
  import Refused from '../ui/Refused.svelte'
  import Row from '../ui/Row.svelte'
  import Status from '../ui/Status.svelte'
  import Switch from '../ui/Switch.svelte'
  import GameHook from './GameHook.svelte'

  const s = $derived(app.settings)
  let mics = $state<Choice[]>([])
  let screens = $state<Choice[]>([])
  let programs = $state<Program[]>([])
  let quality = $state<Quality>()
  let report = $state('')
  let checking = $state(false)

  api.microphones().then((m) => (mics = m)).catch(() => {})
  api.screens().then((l) => (screens = l)).catch(() => {})

  const level = $derived(app.levels.find((l) => l.id === s.level))
  const bitrates = $derived([...new Set([5, 10, 15, 20, 30, 50, ...(s.bitrate ? [s.bitrate] : [])])].sort((a, b) => a - b))
  const sections = ['Recording', 'Sound', 'Hotkeys', 'Games', 'Sharing', 'General']
  let scroller: HTMLElement
  let at = $state(sections[0])
  function spy() {
    const top = scroller.getBoundingClientRect().top + 80
    const end = scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 4
    at = end ? sections.at(-1)! : (sections.findLast((id) => document.getElementById(id)!.getBoundingClientRect().top <= top) ?? sections[0])
  }

  async function check() {
    checking = true
    await quality?.check(6)
    checking = false
  }

  async function pickFolder() {
    const folder = await api.pickFolder().catch(fail)
    if (folder) change({ folder })
  }

  async function disconnect() {
    const yes = await ask({ title: 'Disconnect YouTube?', text: 'Your videos stay online. To change or delete them in Cliper, connect again.', action: 'Disconnect' })
    if (yes) attempt(async () => { app.account = await api.disconnect() }, 'Disconnected')
  }

  const without = (list: Program[], p: Program) => list.filter((q) => q.exe.toLowerCase() !== p.exe.toLowerCase())
  const mark = (p: Program, list: 'games' | 'ignored') => change({ games: without(s.games, p), ignored: without(s.ignored, p), [list]: [...without(s[list], p), p] })
  const set = <K extends keyof Settings>(key: K) => (value: Settings[K]) => change({ [key]: value })
</script>

<div class="page">
  <header data-tauri-drag-region>
    <h1>Settings</h1>
    <div class="gap" data-tauri-drag-region></div>
    <Status />
  </header>
  <div class="body">
    <nav>
      {#each sections as id (id)}
        <button class={{ on: at === id }} onclick={() => document.getElementById(id)?.scrollIntoView({ behavior: 'smooth' })}>{id}</button>
      {/each}
    </nav>
    <div class="scroll" bind:this={scroller} onscroll={spy}>
      <h2 id="Recording">Recording</h2>
      <section>
        <Row title="Picture quality" text="The test takes about 20 seconds. Close games first.">
          <button class="btn" disabled={checking} onclick={check}>{checking ? 'Testing' : 'Test this computer'}</button>
          {#snippet below()}
            <div class="inner"><Quality bind:this={quality} value={s.level} change={(level, byHand) => change({ level, autoLevel: !byHand })} checked={(r) => (report = r)} /></div>
          {/snippet}
        </Row>
        {#if report}
          <Row title="Check report" text="Shows how well this computer copes, and how recording went in your last games.">
            <button class="btn" onclick={() => attempt(() => api.saveReport(report))}>Save as text file</button>
          </Row>
        {/if}
        <Row title="Bitrate" text="More keeps quick movement cleaner, but makes larger files.">
          <select class="field" aria-label="Bitrate" value={s.bitrate ?? ''} onchange={(e) => change({ bitrate: +e.currentTarget.value || null })}>
            <option value="">Standard ({level?.mbit} Mbit/s)</option>
            {#each bitrates as b (b)}<option value={b}>{b} Mbit/s</option>{/each}
          </select>
        </Row>
        <Row title="Clip length" text="How far back a clip goes. {level ? `Needs about ${size(rate(level) * s.bufferSecs)}, part of it on the disk if it's long.` : ''}">
          <ClipLength value={s.bufferSecs} change={set('bufferSecs')} />
        </Row>
        <Row title="Only while a game runs" text={s.onlyGames ? 'Cliper sleeps until you play.' : 'Cliper always records the screen, also your desktop.'}>
          <Switch label="Only while a game runs" on={s.onlyGames} change={set('onlyGames')} />
        </Row>
        {#if screens.length > 1}
          <Row title="Screen" text="Used when no game is running. Games are found on any screen.">
            <select class="field" aria-label="Screen" value={s.screen ?? ''} onchange={(e) => change({ screen: e.currentTarget.value || null })}>
              <option value="">Main screen</option>
              {#each screens as c (c.id)}<option value={c.id}>{c.name}</option>{/each}
            </select>
          </Row>
        {/if}
        {#if app.hasBattery}
          <Row title="Pause on battery" text="Saves power when the laptop is not plugged in.">
            <Switch label="Pause on battery" on={s.pauseOnBattery} change={set('pauseOnBattery')} />
          </Row>
        {/if}
        <Row title="Clips folder" text={s.folder}>
          <button class="icon" aria-label="Open folder" title="Open folder" onclick={() => attempt(api.openClipsFolder)}><FolderOpen size={17} /></button>
          <button class="btn" onclick={pickFolder}>Change</button>
        </Row>
      </section>

      <h2 id="Sound">Sound</h2>
      <section>
        <Row title="What to record">
          {#snippet below()}
            <div class="inner">
              <Options
                label="What to record"
                value={s.soundSource}
                change={set('soundSource')}
                options={[
                  { value: 'everything', label: 'Everything you hear', text: 'The game, voice chat, music. One track.' },
                  { value: 'game', label: 'Only the game', text: 'No Discord, no music, nothing else.', disabled: !app.canRecordGame },
                  { value: 'separate', label: 'Game and everything else, on two tracks', text: 'Mute or turn down either one in the editor.', disabled: !app.canRecordGame },
                ]}
              />
              {#if !app.canRecordGame}<p class="small">Recording a single program needs Windows 10 version 2004 or newer.</p>{/if}
            </div>
          {/snippet}
        </Row>
        <Row title="Microphone" text="Gets its own track, so you can mute it later.">
          <Switch label="Microphone" on={s.mic} change={set('mic')} />
        </Row>
        {#if s.mic}
          <Row title="Device">
            <select class="field wide" aria-label="Microphone device" value={s.micDevice ?? ''} onchange={(e) => change({ micDevice: e.currentTarget.value || null })}>
              <option value="">Windows default</option>
              {#each mics as m (m.id)}<option value={m.id}>{m.name}</option>{/each}
            </select>
          </Row>
          <Row title="Microphone volume" text="{Math.round(s.micGain * 100)}%">
            <div class="slider">
              <input
                type="range"
                min="0"
                max="3"
                step="0.05"
                value={s.micGain}
                style:--at="{(s.micGain / 3) * 100}%"
                aria-label="Microphone volume"
                oninput={(e) => (app.settings.micGain = e.currentTarget.valueAsNumber)}
                onchange={(e) => change({ micGain: e.currentTarget.valueAsNumber })}
              />
            </div>
          </Row>
        {/if}
      </section>

      <h2 id="Hotkeys">Hotkeys</h2>
      <section>
        <Row title="Save clip" text="Click the field, then press the keys. Backspace removes a hotkey.">
          <KeyInput label="Save clip" value={s.saveKey} works={app.keys[0]} change={set('saveKey')} />
        </Row>
        <Row title="Start or stop a long recording">
          <KeyInput label="Long recording" value={s.recordKey} works={app.keys[1]} change={set('recordKey')} />
        </Row>
        <Row title="Mute the microphone">
          <KeyInput label="Mute the microphone" value={s.muteKey} works={app.keys[2]} change={set('muteKey')} />
        </Row>
      </section>

      <h2 id="Games">Games</h2>
      <section>
        <Row title="Add a game" text="Cliper finds most games by itself. If one is missing, start it and pick it here.">
          <Popup side="right">
            {#snippet trigger(toggle)}
              <button
                class="btn"
                onclick={() => {
                  toggle()
                  api.programs().then((p) => (programs = p)).catch(fail)
                }}><Plus size={15} /> Add</button
              >
            {/snippet}
            {#snippet children(close)}
              <div class="programs">
                {#each programs.filter((p) => !s.games.some((g) => g.exe.toLowerCase() === p.exe.toLowerCase())) as p (p.exe)}
                  <button
                    onclick={() => {
                      close()
                      mark(p, 'games')
                    }}><span class="cut">{p.name}</span><kbd class="cut">{p.exe}</kbd></button
                  >
                {:else}
                  <p class="small">No open programs found.</p>
                {/each}
              </div>
            {/snippet}
          </Popup>
        </Row>
        {#each s.games as g (g.exe)}
          <Row title={g.name} text={g.exe}>
            <button class="btn small" onclick={() => mark(g, 'ignored')}>Never record</button>
            <button class="icon" aria-label="Remove {g.name}" title="Remove" onclick={() => change({ games: without(s.games, g) })}><X size={15} /></button>
          </Row>
        {/each}
        {#each s.ignored as g (g.exe)}
          <Row title={g.name} text="{g.exe}, never recorded">
            <button class="btn small" onclick={() => mark(g, 'games')}>Record again</button>
            <button class="icon" aria-label="Remove {g.name}" title="Remove" onclick={() => change({ ignored: without(s.ignored, g) })}><X size={15} /></button>
          </Row>
        {/each}
        {#if s.hook !== undefined}<GameHook />{/if}
      </section>

      <h2 id="Sharing">Sharing</h2>
      <section>
        {#if app.account.available}
          <Row title="YouTube" text={app.account.expired ? 'The sign-in has ended. Connect again.' : (app.account.channel ?? 'Upload to your own channel and delete videos from Cliper.')}>
            {#if app.connecting}
              <button class="btn" onclick={() => api.cancelConnect()}>Cancel sign-in</button>
            {:else}
              {#if app.account.channel}<button class="btn" onclick={disconnect}>Disconnect</button>{/if}
              {#if !app.account.channel || app.account.expired}<button class="btn primary" onclick={connect}>{app.refused ? 'Try again' : 'Connect'}</button>{/if}
            {/if}
            {#snippet below()}<div class={{ inner: app.refused }}><Refused /></div>{/snippet}
          </Row>
        {/if}
        <Row title="Discord file size" text="20 MB without Nitro. Raise it if you have more.">
          <label class="mb">
            <input class="field" type="number" min="1" max="500" value={s.discordMb} aria-label="Discord file size" onchange={(e) => change({ discordMb: Math.min(500, Math.max(1, e.currentTarget.valueAsNumber || 20)) })} /> MB
          </label>
        </Row>
      </section>

      <h2 id="General">General</h2>
      <section>
        <Row title="When you delete a clip" text={s.deleteForever ? 'It is gone at once and frees its space. Cliper asks first.' : 'It waits in the Recycle Bin, so you can get it back.'}>
          <Choices
            label="When you delete a clip"
            value={s.deleteForever}
            change={set('deleteForever')}
            options={[
              { value: true, label: 'Delete for good' },
              { value: false, label: 'Recycle Bin' },
            ]}
          />
        </Row>
        <Row title="Start with Windows" text="Waits in the tray without a window.">
          <Switch label="Start with Windows" on={s.autostart} change={set('autostart')} />
        </Row>
        <Row title="Message when a clip is saved" text="A small note in the corner. It never shows up in your clips.">
          <Switch label="Message when a clip is saved" on={s.toast} change={set('toast')} />
        </Row>
        <Row title="Sound when a clip is saved">
          <Switch label="Sound when a clip is saved" on={s.sound} change={set('sound')} />
        </Row>
        <Row title="Appearance">
          <Choices
            label="Appearance"
            value={s.theme}
            change={set('theme')}
            options={[
              { value: 'dark', label: 'Dark' },
              { value: 'light', label: 'Light' },
              { value: 'system', label: 'Like Windows' },
            ]}
          />
        </Row>
        <Row title="Record without a graphics chip" text="Uses the processor for the video. Games will run slower, so only turn this on if nothing else works.">
          <Switch label="Record without a graphics chip" on={s.allowSoftware} change={set('allowSoftware')} />
        </Row>
      </section>
      <p class="small version">Cliper {app.version}. No accounts, no tracking. Built with FFmpeg (LGPL) and Mediabunny (MPL).</p>
    </div>
  </div>
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  header {
    display: flex;
    flex: none;
    align-items: center;
    height: 72px;
    padding: 14px 152px 0 24px;
  }
  .gap {
    flex: 1;
    align-self: stretch;
  }
  .body {
    display: grid;
    flex: 1;
    grid-template-columns: 148px minmax(0, 1fr);
    min-height: 0;
  }
  nav {
    display: grid;
    align-content: start;
    gap: 2px;
    padding: 10px 12px 0 12px;
  }
  nav button {
    height: 32px;
    padding: 0 12px;
    border-radius: 8px;
    color: var(--muted);
    text-align: left;
    transition: color var(--fast);
  }
  nav button:hover,
  nav .on {
    color: var(--text);
  }
  nav .on {
    font-weight: 500;
    background: var(--hover);
  }
  .scroll {
    /* The bar for scrolling belongs to the edge of the window, the content does not. */
    padding: 0 max(16px, 100% - 676px) 24px 8px;
    overflow: hidden auto;
  }
  h2 {
    padding: 10px 2px 10px;
  }
  section {
    margin-bottom: 18px;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface);
  }
  .inner {
    margin-top: 8px;
  }
  .inner p {
    margin-top: 8px;
    color: var(--muted);
  }
  .wide {
    max-width: 320px;
  }
  .slider {
    width: 220px;
  }
  .mb input {
    width: 72px;
    margin-right: 6px;
  }
  .programs {
    width: 340px;
    max-height: 300px;
    overflow: auto;
  }
  .programs button {
    display: flex;
    align-items: center;
    gap: 12px;
    width: 100%;
    height: 34px;
    padding: 0 10px;
    border-radius: 8px;
    text-align: left;
  }
  .programs button:hover {
    background: var(--hover);
  }
  .programs span {
    flex: 1;
  }
  .programs kbd {
    max-width: 130px;
  }
  .programs p {
    padding: 8px 10px;
    color: var(--muted);
  }
  .version {
    padding: 0 2px 40px;
    color: var(--faint);
  }
</style>
