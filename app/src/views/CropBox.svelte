<!-- The frame for choosing which part of the picture to keep. -->
<script lang="ts">
  import type { Crop } from '../lib/api'
  import { follow } from '../lib/follow'
  import { resize } from '../lib/parts'

  let { crop, shape, change }: { crop: Crop; shape: number | null; change: (c: Crop) => void } = $props()

  let box: HTMLElement
  const grips = $derived(shape ? ['nw', 'ne', 'sw', 'se'] : ['nw', 'ne', 'sw', 'se', 'n', 's', 'w', 'e'])

  function drag(e: PointerEvent, grip: string) {
    if (e.button) return
    e.stopPropagation()
    const old = crop
    const { width, height } = box.getBoundingClientRect()
    follow(e, (x, y) => {
      const [dx, dy] = [x / width, y / height]
      const keep = (v: number, size: number) => Math.min(1 - size, Math.max(0, v))
      change(grip ? resize(old, grip, dx, dy, shape) : { ...old, x: keep(old.x + dx, old.w), y: keep(old.y + dy, old.h) })
    })
  }
</script>

<div class="area" bind:this={box}>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="crop"
    style:left="{crop.x * 100}%"
    style:top="{crop.y * 100}%"
    style:width="{crop.w * 100}%"
    style:height="{crop.h * 100}%"
    onpointerdown={(e) => drag(e, '')}
  >
    {#each grips as g (g)}<i class="{g} {g.length === 1 ? 'edge' : 'corner'}" onpointerdown={(e) => drag(e, g)}></i>{/each}
  </div>
</div>

<style>
  .area {
    position: absolute;
    inset: 0;
    overflow: hidden;
  }
  .crop {
    position: absolute;
    border: 1.5px solid #fff;
    box-shadow: 0 0 0 4000px #000000a6;
    cursor: move;
  }
  /* Thirds help to place the subject. */
  .crop::before,
  .crop::after {
    content: '';
    position: absolute;
    pointer-events: none;
  }
  .crop::before {
    inset: 33.33% 0;
    border-block: 1px solid #ffffff3d;
  }
  .crop::after {
    inset: 0 33.33%;
    border-inline: 1px solid #ffffff3d;
  }
  i {
    position: absolute;
    z-index: 1;
  }
  .corner {
    width: 24px;
    height: 24px;
    border: 0 solid #fff;
  }
  .nw {
    top: -1px;
    left: -1px;
    border-width: 4px 0 0 4px;
    cursor: nwse-resize;
  }
  .ne {
    top: -1px;
    right: -1px;
    border-width: 4px 4px 0 0;
    cursor: nesw-resize;
  }
  .sw {
    bottom: -1px;
    left: -1px;
    border-width: 0 0 4px 4px;
    cursor: nesw-resize;
  }
  .se {
    bottom: -1px;
    right: -1px;
    border-width: 0 4px 4px 0;
    cursor: nwse-resize;
  }
  .n,
  .s {
    left: 22px;
    right: 22px;
    height: 18px;
    cursor: ns-resize;
  }
  .n {
    top: -8px;
  }
  .s {
    bottom: -8px;
  }
  .w,
  .e {
    top: 22px;
    bottom: 22px;
    width: 18px;
    cursor: ew-resize;
  }
  .w {
    left: -8px;
  }
  .e {
    right: -8px;
  }
</style>
