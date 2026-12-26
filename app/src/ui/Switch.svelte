<script lang="ts">
  let { on, change, label, disabled = false }: { on: boolean; change: (on: boolean) => void; label: string; disabled?: boolean } = $props()
</script>

<button class={['switch', { on }]} role="switch" aria-checked={on} aria-label={label} {disabled} onclick={() => change(!on)}>
  <span></span>
</button>

<style>
  .switch {
    flex: none;
    width: 38px;
    height: 22px;
    padding: 3px;
    border-radius: 11px;
    background: var(--line-strong);
    transition: background var(--fast);
  }
  .switch.on {
    background: var(--accent);
  }
  span {
    display: block;
    width: 16px;
    height: 16px;
    border-radius: 50%;
    background: #fff;
    transition: transform var(--fast);
  }
  .on span {
    transform: translateX(16px);
  }
</style>
