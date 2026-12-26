<!-- Shown once. Everything is preselected, so "Start" is all it takes. -->
<script lang="ts">
  import { app, change } from '../lib/store.svelte'
  import ClipLength from '../ui/ClipLength.svelte'
  import KeyInput from '../ui/KeyInput.svelte'
  import Logo from '../ui/Logo.svelte'
  import Quality from '../ui/Quality.svelte'
  import Row from '../ui/Row.svelte'
  import Switch from '../ui/Switch.svelte'

  // Kept here until the end, so that nothing starts before the user says so.
  let chosen = $state({
    level: app.settings.level,
    autoLevel: true,
    bufferSecs: app.settings.bufferSecs,
    saveKey: app.settings.saveKey,
    mic: app.settings.mic,
    autostart: true,
  })

  function pick(level: string, byHand: boolean) {
    // The test does not overrule the user.
    if (byHand) chosen.autoLevel = false
    if (byHand || chosen.autoLevel) chosen.level = level
  }
</script>

<div class="drag" data-tauri-drag-region></div>
<div class="scroll">
  <div class="column">
    <Logo size={40} />
    <h1>Never miss a good moment</h1>
    <p class="note">Cliper runs quietly while you play. Press a key after something great happened, and it's saved.</p>

    <section>
      <Row title="Picture quality">
        {#snippet below()}
          <div class="levels"><Quality auto across value={chosen.level} change={pick} /></div>
        {/snippet}
      </Row>
      <Row title="Clip length" text="How far back a clip goes.">
        <ClipLength value={chosen.bufferSecs} change={(v) => (chosen.bufferSecs = v)} />
      </Row>
      <Row title="Save key" text="Works inside games.">
        <KeyInput label="Save key" value={chosen.saveKey} change={(v) => (chosen.saveKey = v || 'F8')} />
      </Row>
      <Row title="Record my microphone" text="On its own track, so you can mute it later.">
        <Switch label="Record my microphone" on={chosen.mic} change={(v) => (chosen.mic = v)} />
      </Row>
      <Row title="Start with Windows" text="Cliper waits in the tray until you play.">
        <Switch label="Start with Windows" on={chosen.autostart} change={(v) => (chosen.autostart = v)} />
      </Row>
    </section>

    <button class="btn primary" onclick={() => change({ ...chosen, ready: true })}>Start</button>
  </div>
</div>

<style>
  .drag {
    position: fixed;
    inset: 0 0 auto;
    height: 40px;
  }
  .scroll {
    height: 100%;
    padding: 32px 24px;
    overflow: auto;
  }
  .column {
    display: grid;
    justify-items: center;
    width: 600px;
    max-width: 100%;
    min-height: 100%;
    align-content: center;
    margin: 0 auto;
    text-align: center;
  }
  h1 {
    margin-top: 16px;
  }
  .note {
    max-width: 420px;
    margin-top: 6px;
  }
  section {
    width: 100%;
    margin: 24px 0;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface);
    text-align: left;
  }
  .levels {
    margin-top: 6px;
  }
  .btn {
    width: 200px;
    height: 40px;
  }
</style>
