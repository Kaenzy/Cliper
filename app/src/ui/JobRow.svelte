<script lang="ts">
  import { Copy, FolderOpen, RotateCcw, X } from '@lucide/svelte'
  import { api, type Job } from '../lib/api'
  import { folderOf, nameOf, place } from '../lib/format'
  import { attempt } from '../lib/store.svelte'

  let { job, compact = false }: { job: Job; compact?: boolean } = $props()

  const active = $derived(job.state === 'running' || job.state === 'waiting')
  const text = $derived(
    {
      waiting: 'Waiting',
      running: job.progress ? `${job.step} ${Math.round(job.progress * 100)}%` : job.step,
      done: job.outcome.note,
      failed: job.error,
      cancelled: 'Cancelled',
    }[job.state],
  )
</script>

<div class={['job', { compact }]}>
  <div class="top">
    <strong class="cut">{job.action}<span>{job.title}</span></strong>
    {#if active}
      <button class="icon" aria-label="Cancel" title="Cancel" onclick={() => api.cancelJob(job.id)}><X size={14} /></button>
    {:else if job.state !== 'done'}
      <button class="icon" aria-label="Try again" title="Try again" onclick={() => api.retryJob(job.id)}><RotateCcw size={14} /></button>
    {:else if job.outcome.url}
      <button class="icon" aria-label="Copy link" title="Copy link" onclick={() => attempt(() => api.copyText(job.outcome.url!), 'Link copied')}><Copy size={14} /></button>
    {:else}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <button
        class="icon"
        aria-label="Show in folder"
        title="Show in folder. Drag it into Discord to send it."
        draggable="true"
        ondragstart={(e) => {
          e.preventDefault()
          attempt(() => api.drag({ file: job.outcome.path }))
        }}
        onclick={() => attempt(() => api.showInFolder({ file: job.outcome.path }))}><FolderOpen size={14} /></button
      >
      {#if !compact}
        <button class="icon" aria-label="Copy file" title="Copy file" onclick={() => attempt(() => api.copyFiles({ file: job.outcome.path }), 'File copied. Paste it with Ctrl+V.')}><Copy size={14} /></button>
      {/if}
    {/if}
  </div>
  {#if active}
    <div class="bar"><i style:transform="scaleX({job.state === 'running' ? Math.max(0.02, job.progress) : 0})"></i></div>
  {/if}
  <p class={['small', { bad: job.state === 'failed' }]} title={text}>{text}</p>
  {#if job.state === 'done' && job.outcome.path}
    <button class="where small" title="{nameOf(job.outcome.path)}. Click to show it in its folder." onclick={() => attempt(() => api.showInFolder({ file: job.outcome.path }))}>
      <FolderOpen size={13} /><span class="cut">{place(folderOf(job.outcome.path))}</span>
    </button>
  {/if}
</div>

<style>
  .job {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 5px;
  }
  .top {
    display: flex;
    align-items: center;
    height: 20px;
  }
  strong {
    flex: 1;
    font-weight: 500;
  }
  strong span {
    margin-left: 6px;
    color: var(--faint);
    font-weight: 400;
  }
  .icon {
    width: 24px;
    height: 24px;
    margin-right: -4px;
  }
  .bar {
    height: 3px;
    border-radius: 2px;
    background: var(--line-strong);
    overflow: hidden;
  }
  i {
    display: block;
    height: 100%;
    background: var(--accent);
    transform-origin: left;
    transition: transform 160ms linear;
  }
  p {
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .compact p {
    display: -webkit-box;
    overflow: hidden;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 3;
    line-clamp: 3;
  }
  .where {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    color: var(--accent-text);
    text-align: left;
  }
  .where:hover span {
    text-decoration: underline;
  }
  .where :global(svg) {
    flex: none;
  }
  .bad {
    color: var(--red);
  }
</style>
