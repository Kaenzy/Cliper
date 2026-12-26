<!-- A button with a small panel that closes when the user clicks elsewhere or presses Escape. -->
<script lang="ts">
  import type { Snippet } from 'svelte'

  let {
    trigger,
    children,
    side = 'left',
    up = false,
  }: { trigger: Snippet<[() => void, boolean]>; children: Snippet<[() => void]>; side?: 'left' | 'right'; up?: boolean } = $props()

  let open = $state(false)
  let box: HTMLElement
  const close = () => (open = false)
  /** For keyboard shortcuts. Does nothing while the button is disabled. */
  export function toggle() {
    box.querySelector('button')?.click()
  }
</script>

<svelte:window
  onpointerdown={(e) => open && !box.contains(e.target as Node) && close()}
  onkeydowncapture={(e) => {
    if (open && e.key === 'Escape') {
      e.stopPropagation()
      close()
    }
  }}
/>

<div class="popup" bind:this={box}>
  {@render trigger(() => (open = !open), open)}
  {#if open}
    <div class={['menu', { up }]} style:left={side === 'left' ? '0' : 'auto'} style:right={side === 'right' ? '0' : 'auto'}>
      {@render children(close)}
    </div>
  {/if}
</div>

<style>
  .popup {
    position: relative;
  }
  .menu {
    top: calc(100% + 6px);
  }
  .menu.up {
    top: auto;
    bottom: calc(100% + 6px);
  }
</style>
