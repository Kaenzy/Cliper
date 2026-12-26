<script lang="ts">
  import { Minus, Square, X } from '@lucide/svelte'
  import { getCurrentWindow } from '@tauri-apps/api/window'

  const w = getCurrentWindow()
</script>

<div class="buttons">
  <button aria-label="Minimise" tabindex="-1" onclick={() => w.minimize()}><Minus size={15} strokeWidth={1.6} /></button>
  <button aria-label="Maximise" tabindex="-1" onclick={() => w.toggleMaximize()}><Square size={11} strokeWidth={2} /></button>
  <button aria-label="Close" tabindex="-1" class="close" onclick={() => w.close()}><X size={16} strokeWidth={1.6} /></button>
</div>

<style>
  .buttons {
    position: fixed;
    z-index: 40;
    top: 0;
    right: 0;
    display: flex;
  }
  button {
    display: grid;
    place-items: center;
    width: 44px;
    height: 32px;
    color: var(--muted);
    transition: background var(--fast), color var(--fast);
  }
  button:hover {
    background: var(--hover);
    color: var(--text);
  }
  .close:hover {
    background: #c42b1c;
    color: #fff;
  }
</style>
