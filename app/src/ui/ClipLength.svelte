<!-- How far back a clip goes: a few common lengths, or any other one. -->
<script lang="ts">
  import { LENGTHS, typed } from '../lib/lengths'
  import Choices from './Choices.svelte'

  let { value, change }: { value: number; change: (seconds: number) => void } = $props()

  const CUSTOM = 0
  // svelte-ignore state_referenced_locally
  let custom = $state(!LENGTHS.some((l) => l.value === value))
  let first = $state<HTMLInputElement>()

  function pick(v: number) {
    custom = v === CUSTOM
    if (!custom) change(v)
  }
  $effect(() => {
    if (custom) first?.select()
  })

  function type(e: Event) {
    const [minutes, seconds] = [...(e.currentTarget as HTMLElement).closest('.fields')!.querySelectorAll('input')].map((i) => i.valueAsNumber)
    const length = typed(minutes, seconds)
    change(length)
    // Shows what really counts, for example 1 min 30 s after typing 90 seconds.
    for (const [i, n] of [Math.floor(length / 60), length % 60].entries()) {
      ;(e.currentTarget as HTMLElement).closest('.fields')!.querySelectorAll('input')[i].value = String(n)
    }
  }
</script>

<div class="length">
  <Choices label="Clip length" options={[...LENGTHS, { value: CUSTOM, label: 'Custom' }]} value={custom ? CUSTOM : value} change={pick} />
  {#if custom}
    <div class="fields">
      <label><input class="field" type="number" min="0" max="20" value={Math.floor(value / 60)} bind:this={first} onchange={type} /> min</label>
      <label><input class="field" type="number" min="0" max="59" value={value % 60} onchange={type} /> s</label>
    </div>
  {/if}
</div>

<style>
  .length {
    display: grid;
    justify-items: end;
    gap: 8px;
  }
  .fields {
    display: flex;
    gap: 14px;
    animation: appear var(--fast);
  }
  .field {
    width: 60px;
    margin-right: 4px;
    text-align: center;
  }
</style>
