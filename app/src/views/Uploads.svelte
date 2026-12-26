<script lang="ts">
  import { Copy, ExternalLink, Film, Link, Trash2 } from '@lucide/svelte'
  import { api, fileUrl, type Upload, type Visibility } from '../lib/api'
  import { day, duration, remaining, time } from '../lib/format'
  import { app, ask, attempt } from '../lib/store.svelte'
  import Status from '../ui/Status.svelte'

  let busy = $state<number | null>(null)
  let missing = $state<number[]>([])

  const ended = (u: Upload) => u.gone || (u.expires !== null && u.expires <= app.now)

  async function run(u: Upload, work: () => Promise<Upload[]>, text: string) {
    busy = u.id
    await attempt(async () => { app.uploads = await work() }, text)
    busy = null
  }

  async function remove(u: Upload) {
    if (u.provider === 'litterbox' || ended(u)) {
      if (!ended(u)) {
        const yes = await ask({
          title: 'Remove from the list?',
          text: `The link keeps working for another ${remaining(u.expires! - app.now)}. This service can't delete videos early.`,
          action: 'Remove',
        })
        if (!yes) return
      }
      return run(u, () => api.forgetUpload(u.id), 'Removed from the list')
    }
    const yes = await ask({ title: `Delete “${u.title}” from YouTube?`, text: 'The link stops working for everyone. This cannot be undone. Your clip on this computer stays.', action: 'Delete', danger: true, final: true })
    if (yes) run(u, () => api.deleteUpload(u.id), 'Deleted from YouTube')
  }
</script>

<div class="page">
  <header data-tauri-drag-region>
    <h1>Uploads</h1>
    <div class="gap" data-tauri-drag-region></div>
    <Status />
  </header>
  <div class="scroll">
    {#each app.uploads as u (u.id)}
      <article class={{ ended: ended(u), busy: busy === u.id }}>
        <div class="picture">
          {#if missing.includes(u.id)}
            <Film size={20} strokeWidth={1.5} color="var(--faint)" />
          {:else}
            <img src={fileUrl(`${app.pictures}\\${u.id}-upload.jpg`)} alt="" onerror={() => (missing = [...missing, u.id])} />
          {/if}
          {#if u.seconds}<span class="small">{duration(u.seconds)}</span>{/if}
        </div>
        <div class="text">
          <strong class="cut">{u.title}</strong>
          <p class="small">
            {u.provider === 'youtube' ? 'YouTube' : 'Quick link'} · {day(u.made)}, {time(u.made)}
            {#if u.gone}· No longer online{:else if u.expires !== null}· {ended(u) ? 'Expired' : `${remaining(u.expires - app.now)} left`}{/if}
          </p>
        </div>
        {#if !ended(u)}
          {#if u.provider === 'youtube'}
            <select
              class="field"
              aria-label="Who can watch"
              value={u.visibility}
              onchange={(e) => {
                const v = e.currentTarget.value as Visibility
                run(u, () => api.setVisibility(u.id, v), 'Changed on YouTube')
              }}
            >
              <option value="unlisted">Link only</option>
              <option value="private">Only me</option>
              <option value="public">Public</option>
            </select>
          {/if}
          <button class="btn" onclick={() => attempt(() => api.copyText(u.url), 'Link copied')}><Copy size={15} /> Copy link</button>
          <button class="icon" aria-label="Open in browser" title="Open in browser" onclick={() => attempt(() => api.openUrl(u.url))}><ExternalLink size={16} /></button>
        {/if}
        <button class="icon danger" aria-label="Delete" title={u.provider === 'youtube' && !ended(u) ? 'Delete from YouTube' : 'Remove from the list'} onclick={() => remove(u)}><Trash2 size={16} /></button>
      </article>
    {:else}
      <div class="empty">
        <Link size={30} strokeWidth={1.4} />
        <h2>Nothing shared yet</h2>
        <p class="note">Open a clip and press Share. The link shows up here, and you can delete YouTube videos again.</p>
      </div>
    {/each}
  </div>
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  header {
    display: flex;
    flex: none;
    align-items: center;
    height: 72px;
    padding: 14px 152px 0 24px;
  }
  .gap {
    flex: 1;
    align-self: stretch;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    padding: 6px 12px 24px 24px;
    overflow: hidden scroll;
  }
  article {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 0;
    border-bottom: 1px solid var(--line);
    transition: opacity var(--fast);
  }
  .ended .picture,
  .ended .text {
    opacity: 0.5;
  }
  .busy {
    opacity: 0.5;
    pointer-events: none;
  }
  .picture {
    position: relative;
    display: grid;
    flex: none;
    place-items: center;
    width: 112px;
    height: 63px;
    border-radius: 8px;
    background: var(--surface);
    overflow: hidden;
  }
  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .picture span {
    position: absolute;
    right: 5px;
    bottom: 5px;
    padding: 0 5px;
    border-radius: 4px;
    background: #000000b8;
    color: #fff;
  }
  .text {
    flex: 1;
    min-width: 0;
    padding-left: 8px;
  }
  strong {
    display: block;
    font-weight: 500;
  }
  .text p {
    color: var(--muted);
  }
  .empty {
    display: grid;
    justify-items: center;
    gap: 10px;
    max-width: 340px;
    margin: 16vh auto 0;
    color: var(--faint);
    text-align: center;
  }
  .empty h2 {
    margin-top: 6px;
    color: var(--text);
  }
</style>
