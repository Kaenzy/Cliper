<!-- Turns the edit into a new clip. -->
<script lang="ts">
  import { api, type Clip, type Edit } from '../lib/api'
  import { app, attempt, change } from '../lib/store.svelte'
  import Options from '../ui/Options.svelte'

  let { clip, edit, done }: { clip: Clip; edit: Edit; done: () => void } = $props()

  /** How much earlier a cut without quality loss would start. `null` if there is no choice. */
  let early = $state<number | null>(null)
  $effect(() => {
    const simple = edit.parts.length === 1 && !edit.crop
    if (!simple) early = null
    else
      api.plan(clip.id, edit, { kind: 'original', exact: false }).then((p) => {
        const by = edit.parts[0].start - p.parts[0].start
        early = !p.codec && by > 0.5 / clip.fps ? by : null
      }, () => (early = null))
  })
  const exact = $derived(early === null || app.settings.exactCuts)

  function save() {
    done()
    attempt(() => api.export([clip.id], edit, { kind: 'original', exact }, true))
  }
</script>

<div class="form">
  <h2>Save as a new clip</h2>
  <p class="note">It goes into your library. The original stays as it is.</p>
  {#if early !== null}
    <Options
      label="How to cut"
      value={app.settings.exactCuts}
      change={(exactCuts) => change({ exactCuts })}
      options={[
        { value: false, label: 'Instant', text: `No quality loss. Starts ${early.toFixed(1)} s earlier.` },
        { value: true, label: 'To the frame', text: 'Starts exactly at your cut. Takes a little longer.' },
      ]}
    />
  {/if}
  <button class="btn primary" {@attach (el) => el.focus()} onclick={save}>Save clip</button>
</div>

<style>
  .form {
    display: grid;
    gap: 12px;
    width: 300px;
    padding: 12px;
  }
  .note {
    margin-top: -8px;
  }
</style>
