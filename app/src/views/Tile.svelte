<script lang="ts">
  import { Check, Film, Scissors, Star } from '@lucide/svelte'
  import type { Clip } from '../lib/api'
  import { duration, size, time } from '../lib/format'
  import { need, picture } from '../lib/pictures.svelte'
  import { app, label, star } from '../lib/store.svelte'

  let {
    clip,
    selected,
    selecting,
    dated,
    open,
    select,
    menu,
    drag,
  }: {
    clip: Clip
    selected: boolean
    selecting: boolean
    /** Whether the list already shows the date above. */
    dated: boolean
    open: () => void
    select: (e: MouseEvent) => void
    menu: (e: MouseEvent) => void
    drag: () => void
  } = $props()

  const FRAMES = 12
  let frame = $state<number | null>(null)
  let missing = $state(false)
  const version = $derived(app.fresh[clip.id] ?? 0)
  $effect(() => {
    void version
    missing = false
  })

  function scrub(e: PointerEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
    frame = Math.min(FRAMES - 1, Math.max(0, Math.floor(((e.clientX - r.left) / r.width) * FRAMES)))
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class={['tile', { selected, selecting }]}
  oncontextmenu={menu}
  draggable="true"
  ondragstart={(e) => {
    e.preventDefault()
    drag()
  }}
>
  <button
    class="picture"
    aria-label="Open {label(clip)}"
    onclick={(e) => (selecting || e.ctrlKey || e.shiftKey ? select(e) : open())}
    onpointermove={scrub}
    onpointerleave={() => (frame = null)}
  >
    {#if missing}
      <Film size={26} strokeWidth={1.4} color="var(--faint)" />
    {:else}
      <img
        src={picture(clip.id, 'thumb.jpg')}
        alt=""
        decoding="async"
        draggable="false"
        onerror={() => {
          missing = true
          need(clip.id)
        }}
      />
      {#if frame !== null}
        <span class="strip" style:background-image="url({picture(clip.id, 'strip.jpg')})" style:background-position-x="{(frame / (FRAMES - 1)) * 100}%"></span>
        <i style:transform="scaleX({(frame + 1) / FRAMES})"></i>
      {/if}
    {/if}
    <span class="length small">{duration(clip.seconds)}</span>
  </button>
  <button class="check" role="checkbox" aria-checked={selected} aria-label="Select" onclick={select}>
    {#if selected}<Check size={13} strokeWidth={3} />{/if}
  </button>
  <button class={['star', { on: clip.favourite }]} aria-label="Favourite" aria-pressed={clip.favourite} onclick={() => star([clip])}>
    <Star size={16} fill={clip.favourite ? 'currentColor' : 'none'} />
  </button>
  <div class="text">
    <strong class="cut">{label(clip)}</strong>
    <span class="small cut">
      {#if clip.edit}<Scissors size={11} aria-label="Edited" />{/if}
      {#if clip.title && clip.game && !clip.title.startsWith(clip.game)}{clip.game} ·{/if}
      {dated ? time(clip.made) : new Date(clip.made).toLocaleDateString()} · {size(clip.bytes)}
    </span>
  </div>
</div>

<style>
  .tile {
    position: relative;
    min-width: 0;
  }
  .picture {
    position: relative;
    display: grid;
    place-items: center;
    width: 100%;
    aspect-ratio: 16 / 9;
    border-radius: 10px;
    background: var(--surface);
    overflow: hidden;
  }
  .picture::after {
    content: '';
    position: absolute;
    inset: 0;
    border: 1px solid var(--line);
    border-radius: inherit;
    transition: border-color var(--fast);
  }
  .tile:hover .picture::after {
    border-color: var(--line-strong);
  }
  .tile.selected .picture::after {
    border: 2px solid var(--accent);
  }
  img,
  .strip {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .strip {
    background-size: 1200% 100%;
  }
  i {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    height: 3px;
    background: var(--accent);
    transform-origin: left;
  }
  .length {
    position: absolute;
    right: 8px;
    bottom: 8px;
    padding: 1px 6px;
    border-radius: 5px;
    background: #000000b8;
    color: #fff;
    font-weight: 500;
  }
  .check,
  .star {
    position: absolute;
    top: 8px;
    display: grid;
    place-items: center;
    opacity: 0;
    color: #fff;
    transition: opacity var(--fast);
  }
  .check {
    left: 8px;
    width: 22px;
    height: 22px;
    border: 1.5px solid #ffffffd9;
    border-radius: 6px;
    background: #00000080;
  }
  .star {
    right: 6px;
    width: 28px;
    height: 28px;
    border-radius: 7px;
    background: #00000080;
  }
  .tile:hover .check,
  .tile:hover .star,
  .check:focus-visible,
  .star:focus-visible,
  .selecting .check,
  .star.on {
    opacity: 1;
  }
  .star.on {
    color: var(--amber);
  }
  :global([data-theme='light']) .star.on {
    color: #ffc94d;
  }
  .selected .check {
    border-color: transparent;
    background: var(--accent);
    color: var(--on-accent);
  }
  .text {
    display: grid;
    padding: 8px 2px 0;
  }
  strong {
    font-weight: 500;
  }
  .text .small {
    color: var(--faint);
  }
  .text :global(svg) {
    display: inline;
    margin-right: 2px;
    vertical-align: -1px;
  }
</style>
