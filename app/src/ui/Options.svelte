<!-- A list of options with an explanation each, of which exactly one is active. -->
<script lang="ts" generics="T">
  type Option = { value: NoInfer<T>; label: string; text?: string; disabled?: boolean; badge?: string }
  let { options, value, change, label, across = false }: { options: Option[]; value: T; change: (v: T) => void; label: string; across?: boolean } = $props()
</script>

<div class={['options', { across }]} role="radiogroup" aria-label={label}>
  {#each options as o (o.value)}
    <button role="radio" aria-checked={o.value === value} class={{ on: o.value === value }} disabled={o.disabled} onclick={() => change(o.value)}>
      <i></i>
      <span>
        <b>{o.label}{#if o.badge && !across}<em class="small">{o.badge}</em>{/if}</b>
        {#if o.text}<small>{o.text}</small>{/if}
        {#if across}<em class="small">{o.badge}&nbsp;</em>{/if}
      </span>
    </button>
  {/each}
</div>

<style>
  .options {
    display: grid;
    gap: 4px;
  }
  .across {
    grid-auto-columns: 1fr;
    grid-auto-flow: column;
    gap: 8px;
  }
  .across em {
    margin: 0;
  }
  button {
    display: flex;
    gap: 11px;
    padding: 9px 11px;
    border: 1px solid var(--line);
    border-radius: 9px;
    text-align: left;
    transition: background var(--fast), border-color var(--fast);
  }
  button:hover:not(:disabled) {
    border-color: var(--line-strong);
  }
  .on {
    border-color: var(--accent) !important;
    background: var(--accent-soft);
  }
  i {
    flex: none;
    width: 14px;
    height: 14px;
    margin-top: 3px;
    border: 1.5px solid var(--faint);
    border-radius: 50%;
  }
  .on i {
    border: 4.5px solid var(--accent);
  }
  b {
    display: block;
    font-weight: 500;
  }
  em {
    margin-left: 8px;
    color: var(--accent-text);
    font-style: normal;
  }
  small {
    display: block;
    color: var(--muted);
    font-size: var(--small);
    line-height: 17px;
  }
</style>
