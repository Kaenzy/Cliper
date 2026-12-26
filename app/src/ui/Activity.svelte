<!-- Exports and uploads, wherever the user is. -->
<script lang="ts">
  import { X } from '@lucide/svelte'
  import { api } from '../lib/api'
  import { app } from '../lib/store.svelte'
  import JobRow from './JobRow.svelte'

  const jobs = $derived(app.jobs.toReversed().slice(0, 4))
  const idle = $derived(!app.jobs.some((j) => j.state === 'running' || j.state === 'waiting'))
</script>

{#if jobs.length}
  <section>
    <header class="small">
      Activity
      {#if idle}<button class="icon" aria-label="Clear the list" title="Clear" onclick={() => api.clearJobs()}><X size={13} /></button>{/if}
    </header>
    {#each jobs as job (job.id)}<JobRow {job} compact />{/each}
  </section>
{/if}

<style>
  section {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
    margin-bottom: 14px;
    padding: 10px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--surface);
    animation: appear var(--fast);
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: 18px;
    color: var(--faint);
  }
  .icon {
    width: 22px;
    height: 22px;
    margin-right: -4px;
  }
</style>
