<!-- Exports and uploads as one small button, for the editor. -->
<script lang="ts">
  import { Check, CircleAlert } from '@lucide/svelte'
  import { api } from '../lib/api'
  import { app } from '../lib/store.svelte'
  import JobRow from './JobRow.svelte'
  import Popup from './Popup.svelte'

  const jobs = $derived(app.jobs.toReversed().slice(0, 6))
  const active = $derived(app.jobs.filter((j) => j.state === 'running' || j.state === 'waiting'))
  const progress = $derived(active.reduce((sum, j) => sum + j.progress, 0) / Math.max(1, active.length))
  const failed = $derived(jobs[0]?.state === 'failed')
</script>

{#if jobs.length}
  <Popup side="right">
    {#snippet trigger(toggle)}
      <button class="btn small quiet" title="Exports and uploads" onclick={toggle}>
        {#if active.length}
          <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke-width="2.4">
            <circle cx="8" cy="8" r="6.4" stroke="var(--line-strong)" />
            <circle cx="8" cy="8" r="6.4" stroke="var(--accent)" stroke-linecap="round" pathLength="100" stroke-dasharray="{Math.max(3, progress * 100)} 100" transform="rotate(-90 8 8)" />
          </svg>
          {Math.round(progress * 100)}%
        {:else if failed}<CircleAlert size={16} color="var(--red)" /> Failed{:else}<Check size={16} color="var(--accent-text)" /> Done{/if}
      </button>
    {/snippet}
    {#snippet children(close)}
      <div class="list">
        {#each jobs as job (job.id)}<JobRow {job} />{/each}
        {#if !active.length}
          <button
            class="btn small quiet"
            onclick={() => {
              close()
              api.clearJobs()
            }}>Clear the list</button
          >
        {/if}
      </div>
    {/snippet}
  </Popup>
{/if}

<style>
  .list {
    display: grid;
    gap: 14px;
    width: 300px;
    padding: 10px;
  }
</style>
