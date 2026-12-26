<!-- Ready-made formats, each with the size it will have. -->
<script lang="ts">
  import { FileVideo, Film, FolderOpen, Gem, ImagePlay, MessageCircle, Music, SlidersHorizontal, Smartphone } from '@lucide/svelte'
  import { api, type Clip, type Edit, type Plan, type Preset } from '../lib/api'
  import { place, size } from '../lib/format'
  import { app, attempt } from '../lib/store.svelte'
  import Custom from './Custom.svelte'

  let { clips, edit, done }: { clips: Clip[]; edit: Edit | null; done: () => void } = $props()

  const presets: { icon: typeof Film; name: string; text: string; preset: Preset }[] = [
    { icon: MessageCircle, name: 'Discord', text: `Fits into ${app.settings.discordMb} MB, copied for pasting`, preset: { kind: 'discord', mb: app.settings.discordMb } },
    { icon: FileVideo, name: 'Small file', text: 'Quick to send and to load', preset: { kind: 'small' } },
    { icon: Smartphone, name: 'Vertical', text: '9:16 for TikTok, Reels and Shorts', preset: { kind: 'vertical' } },
    { icon: Film, name: 'GIF', text: 'Normal quality, without sound', preset: { kind: 'gif', mb: null } },
    { icon: ImagePlay, name: 'GIF for Discord', text: `Fits into ${app.settings.discordMb} MB, copied for pasting`, preset: { kind: 'gif', mb: app.settings.discordMb } },
    { icon: Music, name: 'Sound only', text: 'MP3', preset: { kind: 'audio' } },
    { icon: Gem, name: 'Full quality', text: 'MP4, looks as recorded', preset: { kind: 'original', exact: app.settings.exactCuts } },
  ]

  let plans = $state<(Plan | string | undefined)[]>([])
  let custom = $state(false)

  // One clip gets exact numbers. For several, every file has its own.
  $effect(() => {
    if (clips.length !== 1) return
    const { id } = clips[0]
    presets.forEach(async (p, i) => {
      plans[i] = await api.plan(id, edit, p.preset).catch(String)
    })
  })

  function start(preset: Preset) {
    done()
    attempt(() => api.export(clips.map((c) => c.id), edit, preset))
  }
</script>

{#each presets as { icon: Icon, name, text, preset }, i (name)}
  {const plan = $derived(plans[i])}
  <button class="item" disabled={typeof plan === 'string'} title={typeof plan === 'string' ? plan : undefined} onclick={() => start(preset)}>
    <Icon size={18} strokeWidth={1.8} />
    <span>
      <b>{name}</b>
      <small>{typeof plan === 'string' ? plan : text}</small>
    </span>
    {#if plan && typeof plan !== 'string'}
      <em class="small">{plan.format === 'gif' ? '~' : ''}{size(plan.size)}{#if plan.codec}<small>{plan.shape.width < plan.shape.height ? `${plan.shape.width} × ${plan.shape.height}` : `${plan.shape.height}p${plan.shape.fps}`}</small>{/if}</em>
    {/if}
  </button>
{/each}
<hr />
<button onclick={() => (custom = true)}><SlidersHorizontal size={16} /> Choose format and size…</button>
<p class="small where"><FolderOpen size={14} /><span class="cut" title="{app.settings.folder}\Exports">Saved in {place(`${app.settings.folder}\\Exports`)}</span></p>

{#if custom}
  <Custom
    clip={clips[0]}
    count={clips.length}
    {edit}
    close={(preset) => {
      custom = false
      if (preset) start(preset)
    }}
  />
{/if}

<style>
  .item {
    height: 50px;
    width: 340px;
    gap: 13px;
  }
  .item :global(svg) {
    color: var(--muted);
  }
  .item span {
    flex: 1;
    min-width: 0;
  }
  b {
    display: block;
    font-weight: 500;
    line-height: 18px;
  }
  .item span small {
    display: block;
    color: var(--muted);
    font-size: var(--small);
    line-height: 16px;
  }
  em {
    color: var(--text);
    font-style: normal;
    text-align: right;
  }
  em small {
    display: block;
    color: var(--faint);
    font-size: var(--small);
    line-height: 16px;
  }
  .where {
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 340px;
    margin: 4px 0 0;
    padding: 8px 12px 6px;
    border-top: 1px solid var(--line);
    color: var(--muted);
  }
  .where :global(svg) {
    flex: none;
  }
  .where span {
    min-width: 0;
  }
  hr {
    margin: 6px 10px;
    border: 0;
    border-top: 1px solid var(--line);
  }
</style>
