<!-- Export with every option in the user's hands, and the result shown before it starts. -->
<script lang="ts">
  import { api, type Clip, type Codec, type Edit, type Plan, type Preset } from '../lib/api'
  import { size } from '../lib/format'
  import Choices from '../ui/Choices.svelte'

  let { clip, count, edit, close }: { clip: Clip; count: number; edit: Edit | null; close: (p: Preset | null) => void } = $props()

  type Custom = Extract<Preset, { kind: 'advanced' }>
  const names: Record<Codec, string> = { h264: 'H.264, plays everywhere', hevc: 'HEVC, smaller', av1: 'AV1, smallest', vp9: 'VP9' }
  const containers: Record<string, Codec[]> = { mp4: ['h264', 'hevc', 'av1'], mkv: ['h264', 'hevc', 'av1', 'vp9'], mov: ['h264', 'hevc'], webm: ['vp9', 'av1'] }

  let format = $state('mp4')
  let codec = $state<Codec>('h264')
  let height = $state<number | null>(null)
  let fps = $state<number | null>(null)
  let by = $state<'quality' | 'size'>('quality')
  let quality = $state<Custom['quality']>('high')
  let mb = $state(20)
  let able = $state<Codec[]>(['h264'])
  let plan = $state.raw<Plan | string>()

  api.codecs().then((c) => (able = c)).catch(() => {})
  const codecs = $derived(containers[format].filter((c) => able.includes(c)))
  $effect(() => {
    if (!codecs.includes(codec) && codecs.length) codec = codecs[0]
  })
  const preset = $derived<Custom>({ kind: 'advanced', format, codec, height, fps, quality, mb: by === 'size' ? mb || 1 : null })
  $effect(() => {
    api.plan(clip.id, edit, preset).then((p) => (plan = p), (e) => (plan = String(e)))
  })

  const short = $derived(Math.min(clip.width, clip.height))
  const heights = $derived([1080, 720, 540, 480, 360].filter((h) => h < short))
  const rates = $derived([60, 30].filter((f) => f < Math.round(clip.fps)))
</script>

<dialog
  {@attach (d) => (d as HTMLDialogElement).showModal()}
  onclose={(e) => {
    e.stopPropagation()
    close(null)
  }}
  onpointerdown={(e) => e.stopPropagation()}
>
  <h2>{count > 1 ? `Export ${count} clips` : 'Export'}</h2>
  <div class="fields">
    <label for="format">File type</label>
    <select id="format" class="field" bind:value={format}>
      <option value="mp4">MP4</option>
      <option value="mkv">MKV</option>
      <option value="mov">MOV</option>
      <option value="webm">WebM</option>
    </select>
    <label for="codec">Video format</label>
    <select id="codec" class="field" bind:value={codec}>
      {#each codecs as c (c)}<option value={c}>{names[c]}</option>{/each}
    </select>
    <label for="height">Resolution</label>
    <select id="height" class="field" bind:value={height}>
      <option value={null}>{by === 'size' ? 'Automatic' : `As recorded (${short}p)`}</option>
      {#each heights as h (h)}<option value={h}>{h}p</option>{/each}
    </select>
    <label for="fps">Frame rate</label>
    <select id="fps" class="field" bind:value={fps}>
      <option value={null}>{by === 'size' ? 'Automatic' : `As recorded (${Math.round(clip.fps)})`}</option>
      {#each rates as f (f)}<option value={f}>{f} per second</option>{/each}
    </select>
    <span>Limit</span>
    <div>
      <Choices
        label="Limit"
        value={by}
        change={(v) => (by = v)}
        options={[
          { value: 'quality', label: 'Quality' },
          { value: 'size', label: 'File size' },
        ]}
      />
    </div>
    <span></span>
    {#if by === 'quality'}
      <div>
        <Choices
          label="Quality"
          value={quality}
          change={(v) => (quality = v)}
          options={[
            { value: 'high', label: 'High' },
            { value: 'medium', label: 'Medium' },
            { value: 'low', label: 'Low' },
          ]}
        />
      </div>
    {:else}
      <label class="mb"><input class="field" type="number" min="1" max="10000" bind:value={mb} /> MB at most</label>
    {/if}
  </div>
  <p class={['note', { bad: typeof plan === 'string' }]}>
    {#if typeof plan === 'string'}{plan}{:else if plan}{plan.shape.width} × {plan.shape.height}, {plan.shape.fps} fps, about {size(plan.size)}{count > 1 ? ' for the first clip' : ''}{:else}&nbsp;{/if}
  </p>
  <footer>
    <button class="btn" onclick={() => close(null)}>Cancel</button>
    <button class="btn primary" disabled={typeof plan === 'string'} onclick={() => close(preset)}>Export</button>
  </footer>
</dialog>

<style>
  dialog {
    margin: auto;
    padding: 20px;
    width: 440px;
    border: 1px solid var(--line-strong);
    border-radius: 14px;
    background: var(--raised);
    color: var(--text);
    box-shadow: var(--shadow);
    animation: appear var(--fast);
  }
  dialog::backdrop {
    background: #00000080;
  }
  .fields {
    display: grid;
    grid-template-columns: 110px 1fr;
    align-items: center;
    gap: 10px;
    margin-top: 16px;
  }
  .fields > label,
  .fields > span {
    color: var(--muted);
  }
  .mb {
    color: var(--text) !important;
  }
  .mb input {
    width: 84px;
    margin-right: 6px;
  }
  p {
    margin-top: 16px;
  }
  .bad {
    color: var(--red);
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 16px;
  }
</style>
