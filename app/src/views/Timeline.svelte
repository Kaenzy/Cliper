<!-- The finished video from left to right: its pieces on top, one lane per sound track below. -->
<script lang="ts">
  import { AudioLines, Clapperboard, Gamepad2, Link2, Mic, Unlink2, VolumeX } from '@lucide/svelte'
  import { tick, untrack } from 'svelte'
  import { fileUrl, type Clip, type Film } from '../lib/api'
  import { follow } from '../lib/follow'
  import { duration, position } from '../lib/format'
  import { home, landing, locate, long, move, offset, total, type Piece, type Sound } from '../lib/parts'
  import type { Player } from '../lib/player.svelte'

  type Props = {
    clip: Clip
    film: Film | undefined
    waves: string[]
    parts: Piece[]
    sounds: Sound[][]
    volumes: number[]
    player: Player
    /** The track that the tools work on: -1 for the picture, otherwise a sound track. */
    lane: number
    /** The piece in that track. */
    selected: number | null
    /** Whether the sound goes along when the picture is cut. */
    linked: boolean
    zoom: number
    maxZoom: number
    select: (lane: number, id?: number | null) => void
    link: () => void
    /** A drag starts or ends. Everything in between is one step for undo. */
    begin: () => void
    end: () => void
    trim: (id: number, edge: 'start' | 'end', source: number) => void
    reorder: (from: number, to: number) => void
    trimSound: (lane: number, id: number, edge: 'start' | 'end', source: number) => void
    slide: (lane: number, id: number, to: number) => void
    setVolume: (track: number, volume: number) => void
    mute: (track: number) => void
  }
  let {
    clip, film, waves, parts, sounds, volumes, player, lane, selected, linked, zoom = $bindable(), maxZoom = $bindable(), select, link, begin, end, trim, reorder, trimSound, slide, setVolume, mute,
  }: Props = $props()

  /** Free space on the right, to pull a trimmed end out again. */
  const ROOM = 64
  /** Free space on the left, for the handle of the first piece. */
  const PAD = 12
  const FILM = 52
  let box: HTMLElement
  let content: HTMLElement
  let view = $state(0)
  let left = $state(0)

  const fit = $derived(Math.max(100, view - PAD - ROOM) / clip.seconds)
  const scale = $derived(fit * zoom) // pixels per second
  const length = $derived(total(parts))
  /** Sound that is longer than the picture can be seen, but it is not in the finished video. */
  const longest = $derived(Math.max(length, ...sounds.flat().map((s) => s.at + long(s))))
  const width = $derived(Math.max(view - PAD, longest * scale + (zoom > 1 || longest > clip.seconds ? ROOM : 0)))
  $effect(() => {
    maxZoom = Math.min(30, Math.max(1, 400 / fit))
  })

  // The first of several tracks is a mix of the others and has no lane.
  const mixed = $derived(clip.tracks.length > 1 ? 1 : 0)
  const lanes = $derived(clip.tracks.slice(mixed))
  const icons: Record<string, typeof Mic> = { Microphone: Mic, Game: Gamepad2 }

  // ----- Ruler
  const steps = [0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600]
  const step = $derived(steps.find((s) => s * scale >= 68) ?? 1200)
  const ticks = $derived.by(() => {
    const first = Math.max(0, Math.floor(left / scale / step))
    const last = Math.ceil((left + view) / scale / step)
    return Array.from({ length: last - first + 1 }, (_, i) => Math.round((first + i) * step * 10) / 10)
  })

  // ----- Pieces
  /** While the front of a piece is pulled, its back stays in place. */
  let hold = $state<{ index: number; px: number } | null>(null)
  let drag = $state<{ id: number; from: number; to: number; dx: number } | null>(null)
  let trimming = $state<{ lane: number; id: number; edge: 'start' | 'end' } | null>(null)
  let sliding = $state<number | null>(null)
  const order = $derived(drag ? move(parts, drag.from, drag.to) : parts)

  function place(p: Piece, i: number): number {
    if (drag?.id === p.id) return offset(parts, i) * scale + drag.dx
    return offset(order, order.indexOf(p)) * scale + (hold && i >= hold.index ? hold.px : 0)
  }

  /** The sound under a piece moves with it while its front is pulled. */
  const pushed = (s: Sound) => (linked && hold && s.at >= offset(parts, hold.index) - 0.002 ? hold.px : 0)

  const tile = $derived(film ? (FILM * film.width) / film.height : 92)
  function tiles(p: Piece): string[] {
    if (!film) return []
    const rows = Math.ceil(film.count / film.columns)
    return Array.from({ length: Math.ceil((long(p) * scale) / tile) }, (_, k) => {
      const at = p.start + ((k + 0.5) * tile) / scale
      const n = Math.min(film!.count - 1, Math.max(0, Math.floor(at / film!.every)))
      const y = rows > 1 ? (Math.floor(n / film!.columns) / (rows - 1)) * 100 : 0
      return `${((n % film!.columns) / (film!.columns - 1)) * 100}% ${y}%`
    })
  }

  const at = (e: { clientX: number }) => (e.clientX - content.getBoundingClientRect().left) / scale

  function scrub(e: PointerEvent) {
    if (e.button) return
    const was = player.playing
    player.pause()
    player.seek(at(e))
    follow(
      e,
      (_x, _y, m) => player.seek(at(m)),
      () => was && player.play(),
    )
  }

  function grabPiece(e: PointerEvent, p: Piece, i: number) {
    if (e.button) return
    select(-1, p.id)
    if (parts.length === 1) return scrub(e)
    player.pause()
    player.seek(at(e))
    follow(
      e,
      (dx) => (drag = { id: p.id, from: i, to: landing(parts, i, dx / scale), dx }),
      () => {
        if (drag) reorder(drag.from, drag.to)
        drag = null
      },
    )
  }

  function grabEdge(e: PointerEvent, p: Piece, i: number, edge: 'start' | 'end') {
    if (e.button) return
    e.stopPropagation()
    select(-1, p.id)
    player.pause()
    begin()
    trimming = { lane: -1, id: p.id, edge }
    const origin = p[edge]
    // The playhead attracts the edge, so "cut here" is easy to hit.
    const magnet = p.start + player.time - offset(parts, i)
    const near = magnet > p.start && magnet < p.end ? magnet : null
    follow(
      e,
      (dx) => {
        let to = origin + dx / scale
        if (near !== null && Math.abs(to - near) * scale < 7) to = near
        trim(p.id, edge, to)
        const now = parts[i]
        if (edge === 'start') hold = { index: i, px: Math.max(0, now.start - origin) * scale }
        player.peek(edge === 'start' ? now.start : now.end - 0.5 / clip.fps)
      },
      () => {
        hold = null
        trimming = null
        end()
        player.seek(offset(parts, i) + (edge === 'start' ? 0 : long(parts[i]) - 0.5 / clip.fps))
      },
    )
  }

  // ----- Sound pieces
  function grabLane(e: PointerEvent, k: number) {
    if (e.button) return
    select(k)
    scrub(e)
  }

  function grabSound(e: PointerEvent, s: Sound, k: number) {
    if (e.button) return
    e.stopPropagation()
    select(k, s.id)
    // A sound that fills the whole video has no other place to go.
    if (sounds[k].length === 1 && long(s) > length - 0.01) return scrub(e)
    player.pause()
    player.seek(at(e))
    // It snaps to its own picture, the playhead and both ends of the video.
    const own = home(parts, s)
    const places = [own ?? 0, 0, player.time, player.time - long(s), length - long(s)]
    begin()
    follow(
      e,
      (dx) => {
        sliding = s.id
        const to = s.at + dx / scale
        const near = places.filter((p) => Math.abs(p - to) * scale < 7).sort((a, b) => Math.abs(a - to) - Math.abs(b - to))[0]
        slide(k, s.id, near ?? to)
      },
      () => {
        sliding = null
        end()
      },
    )
  }

  function grabSoundEdge(e: PointerEvent, s: Sound, k: number, edge: 'start' | 'end') {
    if (e.button) return
    e.stopPropagation()
    select(k, s.id)
    player.pause()
    begin()
    trimming = { lane: k, id: s.id, edge }
    const origin = s[edge]
    const magnet = s.start + player.time - s.at
    const near = magnet > s.start && magnet < s.end ? magnet : null
    const edgeAt = () => {
      const now = sounds[k].find((q) => q.id === s.id)!
      return Math.min(length - 0.5 / clip.fps, edge === 'start' ? now.at : now.at + long(now))
    }
    follow(
      e,
      (dx) => {
        let to = origin + dx / scale
        if (near !== null && Math.abs(to - near) * scale < 7) to = near
        trimSound(k, s.id, edge, to)
        player.peek(locate(parts, edgeAt()).source)
      },
      (dragged) => {
        trimming = null
        end()
        if (dragged) player.seek(edgeAt())
      },
    )
  }

  // ----- Zoom and scrolling
  async function wheel(e: WheelEvent) {
    if (e.ctrlKey) {
      e.preventDefault()
      const x = e.clientX - box.getBoundingClientRect().left - PAD
      const t = (box.scrollLeft + x) / scale
      zoom = Math.min(maxZoom, Math.max(1, zoom * Math.exp(-e.deltaY / 400)))
      await tick()
      box.scrollLeft = t * scale - x
    } else if (!e.shiftKey && e.deltaY) {
      e.preventDefault()
      box.scrollLeft += e.deltaY
    }
  }

  // Keeps the playhead in sight while playing, and in the middle while zooming with the buttons.
  $effect(() => {
    const x = player.time * scale
    if (!player.playing) return
    untrack(() => {
      if (x < box.scrollLeft || x > box.scrollLeft + view - 24) box.scrollLeft = x - view * 0.08
    })
  })
  export async function zoomTo(z: number) {
    zoom = Math.min(maxZoom, Math.max(1, z))
    await tick()
    box.scrollLeft = player.time * scale - view / 2
  }

  function turn(track: number, raw: number) {
    // Easy to find the way back to the original volume.
    setVolume(track, Math.abs(raw - 1) < 0.04 ? 1 : raw)
  }
</script>

<div class="timeline">
  <div class="heads">
    <button
      class={['link small', { off: !linked }]}
      aria-pressed={linked}
      title={linked ? 'When you cut or move the video, its sound goes along. Click to edit the video alone.' : 'The video is edited alone and the sound stays where it is. Click to keep them together.'}
      onclick={link}
    >
      {#if linked}<Link2 size={14} /> Sound follows video{:else}<Unlink2 size={14} /> Video on its own{/if}
    </button>
    <button class={['head film', { on: lane === -1 }]} aria-pressed={lane === -1} title="Work on the video track" style:height="{FILM}px" onclick={() => select(-1)}><Clapperboard size={15} /> Video</button>
    {#each lanes as name, i (i)}
      {const Icon = $derived(icons[name] ?? AudioLines)}
      {const v = $derived(volumes[i] ?? 1)}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class={['head', { on: lane === i }]} onpointerdown={() => select(i)} onfocusin={() => select(i)}>
        <button class={['icon', { off: v === 0 }]} aria-label={v ? `Mute ${name}` : `Unmute ${name}`} title={v ? 'Mute' : 'Unmute'} onclick={() => mute(i)}>
          {#if v}<Icon size={15} />{:else}<VolumeX size={15} />{/if}
        </button>
        <div class="volume">
          <span class="small"><span class="cut">{name}</span><b class={{ changed: v !== 1 }}>{Math.round(v * 100)}%</b></span>
          <input
            type="range"
            min="0"
            max="2"
            step="0.01"
            value={v}
            style:--at="{v * 50}%"
            aria-label="Volume of {name}"
            title="Double-click for 100%"
            onpointerdown={begin}
            oninput={(e) => {
              begin()
              turn(i, e.currentTarget.valueAsNumber)
            }}
            onchange={end}
            ondblclick={() => {
              begin()
              setVolume(i, 1)
              end()
            }}
          />
        </div>
      </div>
    {/each}
    {#if !lanes.length}<div class="head small none">No sound in this clip</div>{/if}
  </div>

  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="scroll" style:padding-left="{PAD}px" bind:this={box} bind:clientWidth={view} onscroll={() => (left = box.scrollLeft)} onwheel={wheel}>
    <div class="content" bind:this={content} style:width="{width}px">
      <div class="ruler small" onpointerdown={scrub}>
        {#each ticks as t (t)}<span style:transform="translateX({t * scale}px)">{step < 1 ? position(t).slice(0, -1) : duration(t)}</span>{/each}
      </div>

      <div class={['lane film', { on: lane === -1 }]} style:height="{FILM}px" onpointerdown={(e) => grabLane(e, -1)}>
        {#each parts as p, i (p.id)}
          <div
            class={['piece', { selected: lane === -1 && p.id === selected && (parts.length > 1 || trimming), dragged: p.id === drag?.id, sliding: drag && p.id !== drag.id }]}
            style:width="{long(p) * scale}px"
            style:transform="translateX({place(p, i)}px)"
            onpointerdown={(e) => {
              e.stopPropagation()
              grabPiece(e, p, i)
            }}
          >
            <div class="tiles">
              {#each tiles(p) as at, k (k)}
                <i
                  style:width="{tile}px"
                  style:background-image="url({fileUrl(film!.path)})"
                  style:background-size="{film!.columns * 100}% {Math.ceil(film!.count / film!.columns) * 100}%"
                  style:background-position={at}
                ></i>
              {/each}
            </div>
            <span class="edge start" onpointerdown={(e) => grabEdge(e, p, i, 'start')}><b></b></span>
            <span class="edge end" onpointerdown={(e) => grabEdge(e, p, i, 'end')}><b></b></span>
            {#if trimming?.lane === -1 && trimming.id === p.id}<em class="small {trimming.edge}">{position(long(p))}</em>{/if}
          </div>
        {/each}
      </div>

      {#each lanes as _, i (i)}
        <div class={['lane', { on: lane === i }]} onpointerdown={(e) => grabLane(e, i)}>
          {#each sounds[i] ?? [] as s (s.id)}
            <div
              class={['piece sound', { silent: volumes[i] === 0, selected: lane === i && s.id === selected && (sounds[i].length > 1 || trimming), dragged: lane === i && s.id === sliding, sliding: sliding !== null && s.id !== sliding }]}
              style:width="{long(s) * scale}px"
              style:transform="translateX({s.at * scale + pushed(s)}px)"
              onpointerdown={(e) => grabSound(e, s, i)}
            >
              <div class="wave">
                {#if waves[i + mixed]}
                  <i
                    style:mask-image="url({fileUrl(waves[i + mixed])})"
                    style:mask-size="{clip.seconds * scale}px 100%"
                    style:mask-position="{-s.start * scale}px 0"
                    style:transform="scaleY({Math.max(0.04, volumes[i] ?? 1)})"
                  ></i>
                {/if}
              </div>
              <span class="edge start" onpointerdown={(e) => grabSoundEdge(e, s, i, 'start')}><b></b></span>
              <span class="edge end" onpointerdown={(e) => grabSoundEdge(e, s, i, 'end')}><b></b></span>
              {#if trimming?.lane === i && trimming.id === s.id}<em class="small {trimming.edge}">{position(long(s))}</em>{/if}
            </div>
          {/each}
        </div>
      {/each}
      {#if !lanes.length}<div class="lane"></div>{/if}

      {#if longest > length + 0.01}
        <div class="after" title="The picture ends here, so this sound is not in the finished video." style:left="{length * scale + (hold?.px ?? 0)}px"></div>
      {/if}

      <div class="playhead" style:transform="translateX({player.time * scale}px)"><b></b></div>
    </div>
  </div>
</div>

<style>
  .timeline {
    display: grid;
    grid-template-columns: 208px minmax(0, 1fr);
    border-top: 1px solid var(--line);
    background: var(--surface);
  }
  .heads {
    padding-bottom: 12px;
    border-right: 1px solid var(--line);
  }
  .link {
    display: flex;
    align-items: center;
    gap: 9px;
    width: 100%;
    height: 28px;
    padding: 0 20px;
    color: var(--faint);
    transition: color var(--fast);
  }
  .link:hover {
    color: var(--text);
  }
  .link.off {
    color: var(--amber);
  }
  .head {
    position: relative;
    display: flex;
    width: 100%;
    align-items: center;
    gap: 6px;
    height: 44px;
    margin-top: 6px;
    padding: 0 14px 0 12px;
  }
  .head.film {
    gap: 14px;
    margin-top: 0;
    padding-left: 20px;
    color: var(--muted);
  }
  .head.on {
    color: var(--text);
    background: var(--hover);
  }
  .head.on::before {
    content: '';
    position: absolute;
    inset: 0 auto 0 0;
    width: 3px;
    border-radius: 0 2px 2px 0;
    background: var(--accent);
  }
  .none {
    padding-left: 20px;
    color: var(--faint);
  }
  .icon.off {
    color: var(--red);
  }
  .volume {
    flex: 1;
    min-width: 0;
  }
  .volume .small {
    display: flex;
    justify-content: space-between;
    gap: 6px;
  }
  .volume b {
    color: var(--faint);
    font-weight: 400;
  }
  .volume b.changed {
    color: var(--accent-text);
  }
  .volume input {
    height: 14px;
  }

  .scroll {
    overflow: auto hidden;
  }
  .scroll::-webkit-scrollbar {
    height: 12px;
  }
  .content {
    position: relative;
    height: 100%;
    padding-bottom: 12px;
  }
  .ruler {
    position: relative;
    height: 28px;
    overflow: hidden;
    color: var(--faint);
  }
  .ruler span {
    position: absolute;
    top: 5px;
    padding-left: 5px;
    border-left: 1px solid var(--line-strong);
    line-height: 14px;
    pointer-events: none;
  }
  .lane {
    position: relative;
    height: 44px;
    margin-top: 6px;
  }
  .lane.film {
    margin-top: 0;
  }
  .lane.on::before {
    content: '';
    position: absolute;
    inset: 0;
    border-radius: 7px;
    background: var(--hover);
  }
  .piece {
    position: absolute;
    inset: 0 auto 0 0;
    border-radius: 7px;
  }
  /* A thin line of background between two pieces */
  .piece {
    border-right: 2px solid var(--surface);
    cursor: grab;
  }
  .tiles {
    display: flex;
    height: 100%;
    border-radius: 7px;
    background: var(--line);
    overflow: hidden;
  }
  .tiles i {
    flex: none;
    height: 100%;
  }
  .piece::after {
    content: '';
    position: absolute;
    inset: 0;
    border: 2px solid transparent;
    border-radius: 7px;
    pointer-events: none;
    transition: border-color var(--fast);
  }
  .piece:hover::after {
    border-color: var(--line-strong);
  }
  .piece.selected::after {
    border-color: var(--accent);
  }
  .dragged {
    z-index: 2;
    opacity: 0.85;
    cursor: grabbing;
  }
  .sliding {
    transition: transform var(--fast);
  }
  .edge {
    position: absolute;
    z-index: 1;
    top: 0;
    bottom: 0;
    width: 14px;
    cursor: ew-resize;
  }
  .edge.start {
    left: 0;
  }
  .edge.end {
    right: 0;
  }
  .edge b {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 9px;
    background: var(--text);
    opacity: 0.85;
    transition: opacity var(--fast);
  }
  .edge b::after {
    content: '';
    position: absolute;
    inset: 17px 3.5px;
    border-radius: 1px;
    background: var(--bg);
  }
  .edge.start b {
    left: 0;
    border-radius: 7px 0 0 7px;
  }
  .edge.end b {
    right: 0;
    border-radius: 0 7px 7px 0;
  }
  .piece:hover .edge b,
  .selected .edge b {
    opacity: 1;
  }
  em {
    position: absolute;
    z-index: 3;
    top: 17px;
    padding: 0 7px;
    border-radius: 5px;
    background: #000000c7;
    color: #fff;
    font-style: normal;
    pointer-events: none;
  }
  em.start {
    left: 18px;
  }
  em.end {
    right: 18px;
  }
  /* The handles of sounds only show up when they are needed. */
  .sound .edge b {
    opacity: 0;
  }
  .sound .edge b::after {
    inset: 14px 3.5px;
  }
  .sound em {
    top: 12px;
  }
  .wave {
    position: relative;
    height: 100%;
    border-radius: 7px;
    background: var(--accent-soft);
    overflow: hidden;
  }
  .after {
    position: absolute;
    z-index: 3;
    top: 28px;
    right: 0;
    bottom: 0;
    background: color-mix(in srgb, var(--surface) 72%, transparent);
    pointer-events: none;
  }
  .sound i {
    position: absolute;
    inset: 4px 0;
    background: var(--accent);
    opacity: 0.8;
  }
  .silent .wave {
    background: var(--line);
  }
  .sound.silent i {
    background: var(--faint);
  }
  .playhead {
    position: absolute;
    z-index: 4;
    top: 0;
    bottom: 0;
    left: -1px;
    width: 2px;
    background: var(--text);
    pointer-events: none;
  }
  .playhead b {
    position: absolute;
    top: 14px;
    left: -5px;
    width: 12px;
    height: 12px;
    border-radius: 3px 3px 6px 6px;
    background: var(--text);
  }
</style>
