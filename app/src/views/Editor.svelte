<!-- One clip: watch it, cut it, share it. The recorded file itself never changes. -->
<script lang="ts">
  import {
    ArrowLeft, ArrowLeftToLine, ArrowRightToLine, ArrowUpRight, Copy, Crop as CropIcon, FolderOpen, Link, Maximize, Minimize, Pause, Play, Redo2, RotateCcw, Save, Scissors, Star, Trash2, Undo2, Volume2, VolumeX,
    ZoomIn, ZoomOut,
  } from '@lucide/svelte'
  import { getCurrentWindow } from '@tauri-apps/api/window'
  import { onDestroy } from 'svelte'
  import { api, fileUrl, type Clip, type Crop, type Edit, type Film } from '../lib/api'
  import { gaming } from '../lib/clips'
  import { day, position, size, time } from '../lib/format'
  import {
    cropTo, dropPart, follow, locate, move, movePart, offset, remove, slide, split, splitSound, total, trim, trimPart, trimSound, under, untouched, WHOLE,
    type Piece, type Sound,
  } from '../lib/parts'
  import { Player } from '../lib/player.svelte'
  import { app, attempt, fail, label, remove as removeClips, say, star } from '../lib/store.svelte'
  import Choices from '../ui/Choices.svelte'
  import JobsButton from '../ui/JobsButton.svelte'
  import Popup from '../ui/Popup.svelte'
  import CropBox from './CropBox.svelte'
  import ExportList from './ExportList.svelte'
  import SaveForm from './SaveForm.svelte'
  import ShareForm from './ShareForm.svelte'
  import Timeline from './Timeline.svelte'

  let { id }: { id: number } = $props()

  type State = { parts: Piece[]; sounds: Sound[][]; crop: Crop | null; volumes: number[] }

  const player = new Player()
  let clip = $state.raw<Clip>()
  let film = $state.raw<Film>()
  let waves = $state.raw<string[]>([])
  let problem = $state('')

  // ----- The edit and its history
  let now = $state.raw<State>({ parts: [], sounds: [], crop: null, volumes: [] })
  let past = $state.raw<State[]>([])
  let future = $state.raw<State[]>([])
  let before: State | null = null
  /** The track that the tools work on: -1 for the picture, otherwise a sound track. */
  let lane = $state(-1)
  /** The piece in that track. */
  let selected = $state<number | null>(null)
  /** Whether the sound goes along when the picture is cut. */
  let linked = $state(true)

  const full = $derived<Edit>({
    parts: now.parts.map(({ start, end }) => ({ start, end })),
    sounds: now.sounds.map((l) => l.map(({ start, end, at }) => ({ start, end, at }))),
    crop: now.crop,
    volumes: now.volumes,
  })
  const plain = (l: Sound[]) => untouched(l, clip!.seconds) && l[0].at < 0.001
  const changed = $derived(!!clip && (!untouched(now.parts, clip.seconds) || !now.sounds.every(plain) || !!now.crop || now.volumes.some((v) => v !== 1)))
  const pieces = $derived(lane < 0 ? now.parts.length : (now.sounds[lane]?.length ?? 0))
  const track = $derived(lane < 0 ? 'video' : (clip?.tracks[lane + (clip.tracks.length > 1 ? 1 : 0)] ?? 'sound').toLowerCase())

  function fresh(c: Clip): State {
    const count = c.tracks.length > 1 ? c.tracks.length - 1 : c.tracks.length
    const parts = (c.edit?.parts.length ? c.edit.parts : [{ start: 0, end: c.seconds }]).map((p, i) => ({ ...p, id: i + 1 }))
    return {
      parts,
      sounds: Array.from({ length: count }, (_, i) => c.edit?.sounds?.[i]?.map((s, k) => ({ ...s, id: k + 1 })) ?? follow(parts)),
      crop: c.edit?.crop ?? null,
      volumes: Array.from({ length: count }, (_, i) => c.edit?.volumes[i] ?? 1),
    }
  }

  function show(next: State) {
    now = next
    player.update(next.parts, next.sounds, next.volumes)
    clearTimeout(timer)
    timer = window.setTimeout(store, 400)
  }

  /** One finished change, which undo takes back in one step. */
  function apply(patch: Partial<State>) {
    past = [...past, now].slice(-200)
    future = []
    show({ ...now, ...patch })
  }

  const begin = () => (before ??= now)
  function end() {
    if (before && before !== now) {
      past = [...past, before].slice(-200)
      future = []
    }
    before = null
  }

  function undo() {
    const last = past.at(-1)
    if (!last) return
    past = past.slice(0, -1)
    future = [now, ...future]
    show(last)
    player.seek(player.time)
  }
  function redo() {
    const next = future[0]
    if (!next) return
    future = future.slice(1)
    past = [...past, now]
    show(next)
    player.seek(player.time)
  }

  // Edits are kept with the clip, so nothing is lost when the user leaves.
  let timer = 0
  function store() {
    clearTimeout(timer)
    timer = 0
    const edit = changed ? full : null
    const known = app.clips.find((c) => c.id === id)
    if (known) known.edit = edit
    api.saveEdit(id, edit).catch(fail)
  }

  // ----- Opening
  async function open() {
    try {
      const opened = await api.openClip(id)
      clip = opened.clip
      now = fresh(clip)
      player.update(now.parts, now.sounds, now.volumes)
      await player.load(fileUrl(clip.path), clip.bytes, clip.fps)
      player.play()
      // Decorations of the timeline. They take a moment and nothing depends on them.
      api.film(id).then((f) => (film = f)).catch(() => {})
      api.waves(id).then((w) => (waves = w)).catch(() => {})
    } catch (e) {
      problem = e instanceof Error ? e.message : String(e)
    }
  }
  open()

  onDestroy(() => {
    if (timer) store()
    player.close()
    if (app.full) fullscreen(false)
  })

  function leave() {
    app.open = null
  }

  // ----- Tools. They work on the selected track.
  function select(track: number, id: number | null = null) {
    if (lane === track && id === null) return
    lane = track
    selected = id
  }

  /** The selected piece of the sound track, or the one that plays right now. */
  function soundPiece() {
    const list = now.sounds[lane]
    return list.find((s) => s.id === selected) ?? list[under(list, player.time)]
  }
  const setSound = (list: Sound[], base = now): State => (list === base.sounds[lane] ? base : { ...base, sounds: base.sounds.with(lane, list) })

  function cut() {
    if (lane >= 0) {
      const list = splitSound(now.sounds[lane], player.time)
      if (list === now.sounds[lane]) return
      apply(setSound(list))
      selected = list[under(list, player.time)]?.id ?? null
      return
    }
    const parts = split(now.parts, player.time)
    if (parts === now.parts) return
    apply({ parts })
    selected = parts[locate(parts, player.time).index].id
  }

  function drop() {
    if (lane >= 0) {
      const list = now.sounds[lane]
      const s = soundPiece()
      if (!s) return say('It is already silent here.')
      if (list.length < 2) return say('Split the track first (S), then delete the piece you do not want. To silence all of it, mute it.')
      apply(setSound(list.filter((q) => q.id !== s.id)))
      selected = null
      return
    }
    const at = now.parts.findIndex((p) => p.id === selected)
    const index = at >= 0 ? at : locate(now.parts, player.time).index
    if (now.parts.length < 2) return say('Split the clip first (S), then delete the piece you do not want.')
    const parts = remove(now.parts, now.parts[index].id)
    const to = offset(now.parts, index)
    apply({ parts, sounds: linked ? dropPart(now.parts, now.sounds, index) : now.sounds })
    player.seek(Math.min(to, total(parts) - 0.01))
    selected = parts[Math.min(index, parts.length - 1)].id
  }

  function reorder(from: number, to: number) {
    if (from === to) return
    const parts = move(now.parts, from, to)
    apply({ parts, sounds: linked ? movePart(now.parts, now.sounds, from, to) : now.sounds })
    player.seek(offset(parts, to))
  }

  /** Cuts off everything before or after the playhead in the current piece. */
  function trimHere(edge: 'start' | 'end') {
    if (lane >= 0) {
      const list = now.sounds[lane]
      const s = list[under(list, player.time)]
      if (!s) return say('It is silent here. Move the playhead onto the sound first.')
      apply(setSound(trimSound(list, s.id, edge, s.start + player.time - s.at, clip!.seconds, total(now.parts))))
      selected = s.id
      return
    }
    const { index, source } = locate(now.parts, player.time)
    const next = pull(now, now.parts[index].id, edge, source)
    const parts = next.parts
    apply(next)
    player.seek(offset(parts, index) + (edge === 'end' ? parts[index].end - parts[index].start - 0.5 / clip!.fps : 0))
  }

  /** Moves an edge of a picture piece, with or without its sound. */
  function pull(base: State, id: number, edge: 'start' | 'end', to: number): State {
    const parts = trim(base.parts, id, edge, to, clip!.seconds)
    return { ...base, parts, sounds: linked ? trimPart(base.parts, parts, base.sounds, base.parts.findIndex((p) => p.id === id)) : base.sounds }
  }

  function startOver() {
    apply(fresh({ ...clip!, edit: null }))
    selected = null
    player.seek(0)
  }

  function setVolume(track: number, volume: number) {
    show({ ...now, volumes: now.volumes.with(track, volume) })
  }
  const loud: Record<number, number> = {}
  function mute(track: number) {
    const v = now.volumes[track]
    if (v) loud[track] = v
    apply({ volumes: now.volumes.with(track, v ? 0 : (loud[track] ?? 1)) })
  }

  // ----- Crop
  let cropping = $state(false)
  let draft = $state.raw<Crop>(WHOLE)
  let ratio = $state(0)
  const picture = $derived(clip ? clip.width / clip.height : 16 / 9)
  const ratios = [
    { value: 0, label: 'Free' },
    { value: 16 / 9, label: '16:9' },
    { value: 9 / 16, label: '9:16' },
    { value: 1, label: '1:1' },
    { value: 4 / 5, label: '4:5' },
  ]
  function startCrop() {
    draft = now.crop ?? WHOLE
    const r = (draft.w * picture) / draft.h
    ratio = now.crop ? (ratios.find((o) => o.value && Math.abs(o.value - r) < 0.01)?.value ?? 0) : 0
    cropping = true
  }
  function finishCrop(keep: boolean) {
    cropping = false
    if (!keep) return
    const crop = draft.w > 0.995 && draft.h > 0.995 ? null : draft
    if (JSON.stringify(crop) !== JSON.stringify(now.crop)) apply({ crop })
  }

  // ----- Screen
  let stage = $state({ width: 0, height: 0 })
  const kept = $derived(cropping ? WHOLE : (now.crop ?? WHOLE))
  const frame = $derived.by(() => {
    const shape = (picture * kept.w) / kept.h
    const width = Math.min(stage.width, stage.height * shape)
    return { width, height: width / shape }
  })

  async function fullscreen(on: boolean) {
    app.full = on
    await getCurrentWindow().setFullscreen(on).catch(fail)
  }

  let zoom = $state(1)
  let maxZoom = $state(1)
  let timeline = $state<Timeline>()
  let saving = $state<Popup>()
  let exporting = $state<Popup>()
  let sharing = $state<Popup>()

  const copy = () => attempt(() => api.copyFiles({ ids: [id] }), 'File copied. Paste it with Ctrl+V.')

  function keys(e: KeyboardEvent) {
    const typing = e.target instanceof HTMLInputElement && e.target.type !== 'range'
    if (!clip || typing || e.target instanceof HTMLSelectElement || document.querySelector('dialog[open]')) return
    const key = e.key.toLowerCase()
    const slider = e.target instanceof HTMLInputElement
    let known = true
    if (e.ctrlKey) {
      if (key === 'z') e.shiftKey ? redo() : undo()
      else if (key === 'y') redo()
      else if (key === 's') saving?.toggle()
      else if (key === 'e') exporting?.toggle()
      else if (key === 'u') sharing?.toggle()
      else if (key === 'c') copy()
      else known = false
    } else if (e.altKey) known = false
    else if (key === ' ' || key === 'k') player.toggle()
    else if (key === 'escape') {
      if (cropping) finishCrop(false)
      else if (app.full) fullscreen(false)
      else leave()
    } else if (key === 'enter' && cropping) finishCrop(true)
    else if (key === 'f') fullscreen(!app.full)
    else if (key === 'arrowleft' && !slider) e.shiftKey ? player.seek(player.time - 1) : player.step(-1)
    else if (key === 'arrowright' && !slider) e.shiftKey ? player.seek(player.time + 1) : player.step(1)
    else if ((key === 'arrowup' || key === 'arrowdown') && !slider) select(Math.min(now.sounds.length - 1, Math.max(-1, lane + (key === 'arrowup' ? -1 : 1))))
    else if (key === 'home') player.seek(0)
    else if (key === 'end') player.seek(total(now.parts))
    else if (cropping) known = false
    else if (key === 's') cut()
    else if (key === 'delete' || key === 'backspace') drop()
    else if (key === 'c') startCrop()
    else if (key === 'i') trimHere('start')
    else if (key === 'o') trimHere('end')
    else known = false
    if (known) e.preventDefault()
  }

  async function rename(e: Event) {
    const input = e.currentTarget as HTMLInputElement
    const title = input.value.trim()
    if (!clip || title === label(clip)) return
    const ok = await attempt(async () => {
      app.clips = await api.rename(id, title)
      // The file has a new name too, so the player has to find it again.
      const opened = await api.openClip(id)
      const was = player.playing
      player.pause()
      if (opened.clip.path !== clip!.path) await player.load(fileUrl(opened.clip.path), opened.clip.bytes, opened.clip.fps)
      clip = opened.clip
      player.seek(player.time)
      if (was) player.play()
    })
    if (!ok) input.value = label(clip)
  }

  const current = $derived(app.clips.find((c) => c.id === id))

  // Whoever goes back to the game leaves the preview behind it. With a second screen, one may go on watching.
  let front = $state(true)
  $effect(() => {
    if (!front && app.live.state === 'buffering' && gaming(app.live) && !('isExtended' in screen && screen.isExtended)) player.pause()
  })
</script>

<svelte:window onkeydown={keys} onfocus={() => (front = true)} onblur={() => (front = false)} />
<svelte:document onvisibilitychange={() => document.hidden && player.pause()} />

<div class={['editor', { full: app.full }]}>
  <header data-tauri-drag-region>
    <button class="icon" aria-label="Back" title="Back (Esc)" onclick={leave}><ArrowLeft size={18} /></button>
    {#if clip}
      <div class="name">
        <input
          value={label(clip)}
          aria-label="Name"
          spellcheck="false"
          maxlength="60"
          onchange={rename}
          onkeydown={(e) => {
            if (e.key === 'Escape') e.currentTarget.value = label(clip!)
            if (e.key === 'Enter' || e.key === 'Escape') e.currentTarget.blur()
          }}
        />
        <span class="small cut">{[clip.title && clip.game, `${day(clip.made)}, ${time(clip.made)}`, `${clip.height}p`, size(clip.bytes)].filter(Boolean).join(' · ')}</span>
      </div>
    {/if}
    <div class="gap" data-tauri-drag-region></div>
    {#if clip}
      <JobsButton />
      <button class={['icon star', { on: current?.favourite }]} aria-label="Favourite" title="Favourite" onclick={() => current && star([current])}>
        <Star size={17} fill={current?.favourite ? 'currentColor' : 'none'} />
      </button>
      <button class="icon" aria-label="Copy file" title="Copy the recorded file (Ctrl+C)" onclick={copy}><Copy size={16} /></button>
      <button class="icon" aria-label="Show in folder" title="Show in folder" onclick={() => attempt(() => api.showInFolder({ ids: [id] }))}><FolderOpen size={17} /></button>
      <button class="icon danger" aria-label="Delete clip" title="Delete clip" onclick={async () => (await removeClips([clip!])) && leave()}><Trash2 size={16} /></button>
      <i class="line"></i>
      <Popup side="right" bind:this={saving}>
        {#snippet trigger(toggle)}<button class="btn" title="Save as a new clip (Ctrl+S)" disabled={!changed} onclick={toggle}><Save size={15} /> Save</button>{/snippet}
        {#snippet children(close)}<SaveForm clip={clip!} edit={full} done={close} />{/snippet}
      </Popup>
      <Popup side="right" bind:this={exporting}>
        {#snippet trigger(toggle)}<button class="btn" title="Export (Ctrl+E)" onclick={toggle}><ArrowUpRight size={15} /> Export</button>{/snippet}
        {#snippet children(close)}<ExportList clips={[clip!]} edit={full} done={close} />{/snippet}
      </Popup>
      <Popup side="right" bind:this={sharing}>
        {#snippet trigger(toggle)}<button class="btn primary" title="Share (Ctrl+U)" onclick={toggle}><Link size={15} /> Share</button>{/snippet}
        {#snippet children(close)}<ShareForm clip={clip!} edit={full} done={close} />{/snippet}
      </Popup>
    {/if}
  </header>

  {#if problem || player.problem}
    <div class="problem">
      <h2>This clip can't be opened</h2>
      <p class="note">{problem || player.problem}</p>
      <button class="btn" onclick={leave}>Back to your clips</button>
    </div>
  {:else if clip}
    <!-- svelte-ignore a11y_no_static_element_interactions, a11y_click_events_have_key_events -->
    <div class="stage" onclick={() => !cropping && player.toggle()} ondblclick={() => !cropping && fullscreen(!app.full)}>
      <div class="room" bind:clientWidth={stage.width} bind:clientHeight={stage.height}>
        <div class={['frame', { cropping, ready: player.ready }]} style:width="{frame.width}px" style:height="{frame.height}px">
          <div
            class="picture"
            style:width="{100 / kept.w}%"
            style:height="{100 / kept.h}%"
            style:left="{(-kept.x / kept.w) * 100}%"
            style:top="{(-kept.y / kept.h) * 100}%"
            {@attach (el) => el.append(player.canvas)}
          ></div>
          {#if cropping}<CropBox crop={draft} shape={ratio ? ratio / picture : null} change={(c) => (draft = c)} />{/if}
        </div>
      </div>
    </div>

    <div class="tools">
      <button class="icon play" aria-label={player.playing ? 'Pause' : 'Play'} title="Play or pause (Space)" onclick={() => player.toggle()}>
        {#if player.playing}<Pause size={18} fill="currentColor" />{:else}<Play size={18} fill="currentColor" />{/if}
      </button>
      <span class="clock">{position(player.time)}<small>/ {position(total(now.parts))}</small></span>
      <i class="line"></i>
      {#if cropping}
        <Choices
          label="Proportions"
          options={ratios}
          value={ratio}
          change={(r) => {
            ratio = r
            if (r) draft = cropTo(r, picture, draft)
          }}
        />
        <button class="btn small quiet" disabled={draft.w > 0.995 && draft.h > 0.995} onclick={() => ((ratio = 0), (draft = WHOLE))}>Reset</button>
        <div class="gap"></div>
        <button class="btn small" onclick={() => finishCrop(false)}>Cancel</button>
        <button class="btn small primary" onclick={() => finishCrop(true)}>Apply crop</button>
      {:else}
        <button class="btn small quiet" title="Cut the {track} in two at the playhead (S). Click a track below to choose another one." onclick={cut}><Scissors size={15} /> Split</button>
        <button class="btn small quiet" title="Cut off the {track} before the playhead (I). Or drag the left end of the piece." onclick={() => trimHere('start')}><ArrowLeftToLine size={15} /> Trim start</button>
        <button class="btn small quiet" title="Cut off the {track} after the playhead (O). Or drag the right end of the piece." onclick={() => trimHere('end')}><ArrowRightToLine size={15} /> Trim end</button>
        <button class="btn small quiet" title={lane < 0 ? 'Delete the selected piece (Del)' : 'Silence the selected piece (Del)'} disabled={pieces < 2} onclick={drop}><Trash2 size={15} /> Delete piece</button>
        <button class={['btn small quiet', { active: now.crop }]} title="Crop the picture (C)" onclick={startCrop}><CropIcon size={15} /> Crop</button>
        <i class="line"></i>
        <button class="icon" aria-label="Undo" title="Undo (Ctrl+Z)" disabled={!past.length} onclick={undo}><Undo2 size={16} /></button>
        <button class="icon" aria-label="Redo" title="Redo (Ctrl+Y)" disabled={!future.length} onclick={redo}><Redo2 size={16} /></button>
        <button class="icon" aria-label="Start over" title="Start over: back to the recorded clip" disabled={!changed} onclick={startOver}><RotateCcw size={15} /></button>
        <div class="gap"></div>
        {#if !app.full}
          <button class="icon" aria-label="Zoom out" title="Zoom out (Ctrl and mouse wheel)" disabled={zoom <= 1} onclick={() => timeline?.zoomTo(zoom / 1.6)}><ZoomOut size={16} /></button>
          <button class="icon" aria-label="Zoom in" title="Zoom in (Ctrl and mouse wheel)" disabled={zoom >= maxZoom} onclick={() => timeline?.zoomTo(zoom * 1.6)}><ZoomIn size={16} /></button>
          <i class="line"></i>
        {/if}
        <button class="icon" aria-label="Listening volume" title="Mute the preview. The clip keeps its sound." onclick={() => player.listen(player.loudness ? 0 : 1)}>
          {#if player.loudness}<Volume2 size={17} />{:else}<VolumeX size={17} />{/if}
        </button>
        <input
          class="loudness"
          type="range"
          min="0"
          max="1"
          step="0.01"
          value={player.loudness}
          style:--at="{player.loudness * 100}%"
          aria-label="Listening volume"
          title="How loud you hear the preview. The clip keeps its volume."
          oninput={(e) => player.listen(e.currentTarget.valueAsNumber)}
        />
        <button class="icon" aria-label="Full screen" title="Full screen (F)" onclick={() => fullscreen(!app.full)}>
          {#if app.full}<Minimize size={16} />{:else}<Maximize size={16} />{/if}
        </button>
      {/if}
    </div>

    {#if !app.full}
      <Timeline
        bind:this={timeline}
        bind:zoom
        bind:maxZoom
        {clip}
        {film}
        {waves}
        {player}
        {lane}
        {selected}
        {linked}
        {select}
        {begin}
        {end}
        {reorder}
        {setVolume}
        {mute}
        parts={now.parts}
        sounds={now.sounds}
        volumes={now.volumes}
        link={() => (linked = !linked)}
        trim={(p, edge, to) => show(pull(before ?? now, p, edge, to))}
        trimSound={(_, s, edge, to) => show(setSound(trimSound((before ?? now).sounds[lane], s, edge, to, clip!.seconds, total(now.parts)), before ?? now))}
        slide={(_, s, to) => show(setSound(slide((before ?? now).sounds[lane], s, to, total(now.parts)), before ?? now))}
      />
    {/if}
  {/if}
</div>

<style>
  .editor {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  header {
    display: flex;
    flex: none;
    align-items: center;
    gap: 6px;
    height: 60px;
    padding: 0 148px 0 12px;
  }
  .gap {
    flex: 1;
    align-self: stretch;
  }
  .name {
    display: grid;
    width: 340px;
    min-width: 120px;
    margin-left: 2px;
  }
  .name input {
    height: 24px;
    margin-left: -6px;
    padding: 0 6px;
    border: 0;
    border-radius: 5px;
    outline: none;
    background: none;
    font-size: var(--large);
    font-weight: 600;
    letter-spacing: -0.01em;
    text-overflow: ellipsis;
    user-select: text;
  }
  .name input:hover,
  .name input:focus {
    background: var(--hover);
  }
  .name .small {
    color: var(--faint);
  }
  .star.on {
    color: var(--amber);
  }
  .line {
    flex: none;
    width: 1px;
    height: 20px;
    margin: 0 6px;
    background: var(--line);
  }
  .stage {
    flex: 1;
    min-height: 0;
    padding: 2px 16px 4px;
  }
  .room {
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
  }
  .frame {
    position: relative;
    overflow: hidden;
    border-radius: 8px;
    background: #000;
  }
  .frame:not(.ready) {
    background: var(--surface);
  }
  .picture {
    position: absolute;
  }
  .picture :global(canvas) {
    display: block;
    width: 100%;
    height: 100%;
  }
  .tools {
    display: flex;
    flex: none;
    align-items: center;
    gap: 4px;
    height: 48px;
    padding: 0 16px 0 12px;
  }
  .play {
    color: var(--text);
  }
  .clock {
    min-width: 128px;
    margin-left: 4px;
    font-weight: 500;
  }
  .clock small {
    margin-left: 6px;
    color: var(--faint);
    font-size: inherit;
    font-weight: 400;
  }
  .active {
    color: var(--accent-text);
  }
  .loudness {
    width: 84px;
    margin-right: 6px;
  }
  .problem {
    display: grid;
    flex: 1;
    place-content: center;
    justify-items: center;
    gap: 10px;
    padding-bottom: 60px;
    text-align: center;
  }
  .problem .btn {
    margin-top: 8px;
  }

  /* Full screen: the picture, and the tools while the mouse is near the bottom */
  .full {
    background: #000;
  }
  .full header {
    display: none;
  }
  .full .stage {
    padding: 0;
  }
  .full .frame {
    border-radius: 0;
  }
  .full .tools {
    position: fixed;
    z-index: 5;
    inset: auto 0 0;
    background: var(--bg);
    opacity: 0;
    transition: opacity var(--fast);
  }
  .full .tools:hover,
  .full .tools:focus-within:has(:focus-visible) {
    opacity: 1;
  }
</style>
