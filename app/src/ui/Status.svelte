<!-- What the recorder is doing, and the few things one may want to tell it. -->
<script lang="ts">
  import { ChevronDown, Circle, Pause, Play, Save, Square } from '@lucide/svelte'
  import { api } from '../lib/api'
  import { duration, length } from '../lib/format'
  import { app, attempt } from '../lib/store.svelte'
  import Popup from './Popup.svelte'

  const live = $derived(app.live)
  const recording = $derived(live.recordingSince !== null)
  let now = $state(Date.now())
  $effect(() => {
    if (!recording) return
    now = Date.now()
    const t = setInterval(() => (now = Date.now()), 1000)
    return () => clearInterval(t)
  })

  const secs = $derived(length(app.settings.bufferSecs))
  const byHand = $derived(live.why === 'You paused it')
  const text = $derived(
    recording
      ? `Recording ${duration((now - live.recordingSince!) / 1000)}`
      : { off: 'Off', waiting: 'Waiting for a game', buffering: `Buffering ${secs}`, paused: 'Paused', problem: 'Not recording' }[live.state],
  )
  const detail = $derived.by(() => {
    if (live.state === 'waiting') return 'Cliper starts by itself when you play.'
    if (live.state === 'buffering' || recording) return `${live.game}, ${live.size[1]}p at ${live.size[2]} fps`
    return live.why
  })
  const mood = $derived(recording ? 'red' : live.state === 'buffering' ? 'accent' : live.state === 'problem' ? 'amber' : 'faint')
</script>

<Popup side="right">
  {#snippet trigger(toggle)}
    <button class="btn status" onclick={toggle}>
      <i style:background="var(--{mood})"></i>
      {text}
      <ChevronDown size={14} color="var(--faint)" />
    </button>
  {/snippet}
  {#snippet children(close)}
    <p class="small detail">{detail}</p>
    <button
      disabled={live.state !== 'buffering' && live.state !== 'paused'}
      onclick={() => {
        close()
        attempt(api.saveClip)
      }}><Save size={16} /> Save the last {secs} <kbd>{app.settings.saveKey}</kbd></button
    >
    <button
      onclick={() => {
        close()
        attempt(api.toggleRecording)
      }}
    >
      {#if recording}<Square size={16} /> Stop recording{:else}<Circle size={16} /> Record until stopped{/if}
      <kbd>{app.settings.recordKey}</kbd>
    </button>
    <button
      onclick={() => {
        close()
        attempt(() => api.setPaused(!byHand))
      }}
    >
      {#if byHand}<Play size={16} /> Resume{:else}<Pause size={16} /> Pause Cliper{/if}
    </button>
  {/snippet}
</Popup>

<style>
  .status {
    gap: 9px;
    padding: 0 12px;
  }
  i {
    width: 8px;
    height: 8px;
    border-radius: 50%;
  }
  .detail {
    max-width: 260px;
    padding: 6px 10px 8px;
    color: var(--muted);
  }
</style>
