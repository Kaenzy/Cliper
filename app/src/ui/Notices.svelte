<!-- Things the user should know about, most important first. -->
<script lang="ts">
  import { TriangleAlert, X } from '@lucide/svelte'
  import { api } from '../lib/api'
  import { app, attempt, change } from '../lib/store.svelte'

  const names = ['Save clip', 'Record', 'Mute microphone']
  const taken = $derived(app.keys.findIndex((k) => !k))
  const level = $derived(app.levels.find((l) => l.id === app.live.hint?.level))
</script>

{#if app.live.state === 'problem'}
  <div class="notice">
    <TriangleAlert size={16} color="var(--amber)" />
    <p><b>Cliper can't record.</b> {app.live.why}</p>
    {#if !app.settings.allowSoftware && /encoder/i.test(app.live.why)}
      <button class="btn small" title="This may slow down games" onclick={() => change({ allowSoftware: true, level: 'light' })}>Use the processor instead</button>
    {/if}
  </div>
{/if}
{#if app.live.lowSpace}
  <div class="notice">
    <TriangleAlert size={16} color="var(--amber)" />
    <p><b>The disk is almost full.</b> Delete some clips, or choose another folder in Settings.</p>
  </div>
{/if}
{#if taken >= 0}
  <div class="notice">
    <TriangleAlert size={16} color="var(--amber)" />
    <p><b>“{names[taken]}” has no working hotkey.</b> Another program uses {[app.settings.saveKey, app.settings.recordKey, app.settings.muteKey][taken]}.</p>
    <button class="btn small" onclick={() => (app.view = 'settings')}>Change it</button>
  </div>
{/if}
{#if app.live.hint && level}
  <div class="notice">
    <TriangleAlert size={16} color="var(--amber)" />
    <p><b>{app.live.hint.game} was a bit much.</b> Some frames were skipped. {level.name} quality will run smoother.</p>
    <button
      class="btn small"
      onclick={async () => {
        await change({ level: level.id })
        attempt(api.dismissHint)
      }}>Switch to {level.name}</button
    >
    <button class="icon" aria-label="Dismiss" onclick={() => attempt(api.dismissHint)}><X size={14} /></button>
  </div>
{/if}

<style>
  .notice {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 44px;
    margin: 0 24px 12px;
    padding: 7px 8px 7px 14px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--surface);
  }
  p {
    flex: 1;
    color: var(--muted);
  }
  b {
    color: var(--text);
    font-weight: 500;
  }
</style>
