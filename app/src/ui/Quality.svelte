<!-- The three quality levels, with a test that finds the one this computer can take. -->
<script lang="ts">
  import { listen } from '@tauri-apps/api/event'
  import { onMount } from 'svelte'
  import { api } from '../lib/api'
  import { length, size } from '../lib/format'
  import { app, fail, rate } from '../lib/store.svelte'
  import Options from './Options.svelte'

  type Props = {
    value: string
    change: (id: string, byHand: boolean) => void
    checked?: (report: string) => void
    /** Starts the test without being asked. */
    auto?: boolean
    across?: boolean
  }
  let { value, change, checked, auto = false, across = false }: Props = $props()

  let step = $state('')
  let best = $state('')
  let warning = $state('')

  export async function check(seconds = 5) {
    step = 'Getting ready'
    warning = ''
    const stop = await listen<string>('check', (e) => (step = e.payload))
    try {
      const r = await api.check(seconds)
      best = r.level
      change(r.level, false)
      checked?.(r.report)
      if (!r.hardware) warning = 'This computer has no video encoder that Cliper can use. Recording works, but games may get slower.'
      else if (!r.comfortable) warning = 'Even Light is a bit much for this computer. Games may lose a few frames.'
    } catch (e) {
      fail(e)
    }
    stop()
    step = ''
  }
  onMount(() => {
    if (auto) check(3)
  })

  const about: Record<string, string> = { light: 'For older laptops.', balanced: 'Smooth motion, moderate files.', high: 'Sharpest picture, largest files.' }
  const options = $derived(
    app.levels.map((l) => ({
      value: l.id,
      label: l.name,
      badge: best === l.id ? 'Best for this computer' : '',
      text: across ? `${l.height}p, ${l.fps} fps` : `${l.height}p, ${l.fps} fps. ${about[l.id] ?? ''} ${size(rate(l) * app.settings.bufferSecs)} for ${length(app.settings.bufferSecs)}.`,
    })),
  )
</script>

<Options label="Quality" {across} {options} {value} change={(id) => change(id, true)} />
{#if step}
  <p class="small"><i></i>{step}…</p>
{:else if warning}
  <p class="small warning">{warning}</p>
{/if}

<style>
  p {
    display: flex;
    align-items: center;
    gap: 9px;
    margin-top: 10px;
    color: var(--muted);
  }
  .warning {
    color: var(--amber);
  }
  i {
    width: 12px;
    height: 12px;
    border: 2px solid var(--line-strong);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: turn 800ms linear infinite;
  }
  @keyframes turn {
    to {
      transform: rotate(1turn);
    }
  }
</style>
