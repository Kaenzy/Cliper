<!-- Uploads what the editor shows and copies the link. -->
<script lang="ts">
  import { api, type Clip, type Edit, type Visibility } from '../lib/api'
  import { app, attempt, change, connect, label } from '../lib/store.svelte'
  import Choices from '../ui/Choices.svelte'
  import Refused from '../ui/Refused.svelte'

  let { clip, edit, done }: { clip: Clip; edit: Edit | null; done: () => void } = $props()

  const youtube = $derived(app.account.available)
  const connected = $derived(!!app.account.channel && !app.account.expired)
  let to = $state<'youtube' | 'litterbox'>(app.account.channel || app.connecting || app.refused ? 'youtube' : 'litterbox')
  // svelte-ignore state_referenced_locally
  let title = $state(label(clip))

  const visibilities: { value: Visibility; label: string }[] = [
    { value: 'unlisted', label: 'Link only' },
    { value: 'private', label: 'Only me' },
    { value: 'public', label: 'Public' },
  ]
  const hours = [
    { value: 1, label: '1 hour' },
    { value: 12, label: '12 hours' },
    { value: 24, label: '1 day' },
    { value: 72, label: '3 days' },
  ]

  function share() {
    done()
    attempt(() => api.share(clip.id, edit, app.settings.exactCuts, { provider: to, title, visibility: app.settings.visibility, hours: app.settings.linkHours }))
  }
</script>

<div class="form">
  <h2>Share</h2>
  {#if youtube}
    <Choices
      label="Where"
      value={to}
      change={(v) => (to = v)}
      options={[
        { value: 'litterbox', label: 'Quick link' },
        { value: 'youtube', label: 'YouTube' },
      ]}
    />
  {/if}
  {#if to === 'litterbox'}
    <p class="note">Anyone with the link can watch. No account needed. The video deletes itself after:</p>
    <Choices label="Delete after" value={app.settings.linkHours} change={(linkHours) => change({ linkHours })} options={hours} />
    <p class="small">Hosted by litterbox.catbox.moe. It can't be deleted earlier, so don't share anything private.</p>
  {:else if !connected}
    <p class="note">{app.account.expired ? 'YouTube wants you to sign in again.' : 'Upload to your own channel. You can delete the videos right here in Cliper.'}</p>
    <Refused />
    {#if app.connecting}
      <p class="note">Finish the sign-in in your browser. Google warns about apps it hasn't checked: click Advanced, then “Go to Cliper”.</p>
      <button class="btn" onclick={() => api.cancelConnect()}>Cancel</button>
    {:else}
      <button class="btn primary" onclick={connect}>{app.refused ? 'Try again' : 'Connect YouTube'}</button>
    {/if}
  {:else}
    <input class="field" bind:value={title} maxlength="100" spellcheck="false" aria-label="Title" />
    <Choices label="Who can watch" value={app.settings.visibility} change={(visibility) => change({ visibility })} options={visibilities} />
    <p class="small">Goes to {app.account.channel}.</p>
  {/if}
  {#if to === 'litterbox' || connected}
    <button class="btn primary" onclick={share}>Upload and copy link</button>
  {/if}
</div>

<style>
  .form {
    display: grid;
    justify-items: start;
    gap: 12px;
    width: 336px;
    padding: 12px;
  }
  .field,
  .btn {
    width: 100%;
  }
  .small {
    color: var(--faint);
  }
</style>
