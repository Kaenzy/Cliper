<!-- A row of options of which exactly one is active. -->
<script lang="ts" generics="T">
  let { options, value, change, label }: { options: { value: NoInfer<T>; label: string }[]; value: T; change: (v: T) => void; label: string } = $props()
</script>

<div class="choices" role="radiogroup" aria-label={label}>
  {#each options as o (o.value)}
    <button role="radio" aria-checked={o.value === value} class={{ on: o.value === value }} onclick={() => change(o.value)}>{o.label}</button>
  {/each}
</div>

<style>
  .choices {
    display: inline-flex;
    padding: 3px;
    border: 1px solid var(--line);
    border-radius: 9px;
    background: var(--surface);
  }
  button {
    height: 26px;
    padding: 0 12px;
    border-radius: 6px;
    color: var(--muted);
    white-space: nowrap;
    transition: color var(--fast), background var(--fast);
  }
  button:hover {
    color: var(--text);
  }
  .on {
    background: var(--line-strong);
    color: var(--text);
    font-weight: 500;
  }
</style>
