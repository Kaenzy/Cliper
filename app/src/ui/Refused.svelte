<!-- Why the YouTube sign-in failed, and the page that helps. Stays until the next try. -->
<script lang="ts">
  import { CircleAlert, ExternalLink } from '@lucide/svelte'
  import { api } from '../lib/api'
  import { app, attempt } from '../lib/store.svelte'

  const url = $derived(app.refused.match(/https:\/\/\S+/)?.[0])
  const text = $derived(url ? app.refused.replace(url, '').trim() : app.refused)
</script>

{#if app.refused}
  <div class="refused" role="alert">
    <CircleAlert size={16} color="var(--red)" />
    <p><b>YouTube is not connected</b>{text}</p>
    {#if url}
      <button class="btn small" onclick={() => attempt(() => api.openUrl(url))}>{url.includes('youtube.com') ? 'Create a channel' : 'Open the page'} <ExternalLink size={13} /></button>
    {/if}
  </div>
{/if}

<style>
  .refused {
    display: grid;
    grid-template-columns: 16px minmax(0, 1fr);
    gap: 8px 10px;
    padding: 11px 12px;
    border-radius: 9px;
    background: var(--red-soft);
  }
  .refused > :global(svg) {
    margin-top: 2px;
  }
  p {
    overflow-wrap: anywhere;
    user-select: text;
  }
  b {
    display: block;
    font-weight: 500;
  }
  .btn {
    grid-column: 2;
    justify-self: start;
  }
</style>
