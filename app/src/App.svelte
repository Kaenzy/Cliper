<script lang="ts">
  import { api } from './lib/api'
  import { app, load } from './lib/store.svelte'
  import Question from './ui/Question.svelte'
  import Sidebar from './ui/Sidebar.svelte'
  import Snack from './ui/Snack.svelte'
  import WindowButtons from './ui/WindowButtons.svelte'
  import Editor from './views/Editor.svelte'
  import Library from './views/Library.svelte'
  import Settings from './views/Settings.svelte'
  import Uploads from './views/Uploads.svelte'
  import Welcome from './views/Welcome.svelte'

  const dark = matchMedia('(prefers-color-scheme: dark)')
  let systemDark = $state(dark.matches)
  dark.onchange = (e) => (systemDark = e.matches)

  $effect(() => {
    const theme = app.settings.theme ?? 'dark'
    document.documentElement.dataset.theme = theme === 'system' ? (systemDark ? 'dark' : 'light') : theme
  })

  // The window stays hidden until there is something to see.
  load().then(() => requestAnimationFrame(() => api.reveal()))
</script>

<svelte:window oncontextmenu={(e) => !(e.target instanceof HTMLInputElement) && e.preventDefault()} />

{#if app.problem}
  <div class="problem">
    <h1>Cliper could not load</h1>
    <p class="note">{app.problem}</p>
    <button class="btn" onclick={() => location.reload()}>Try again</button>
  </div>
{:else if app.loaded && !app.settings.ready}
  <Welcome />
{:else if app.loaded}
  <div class={['shell', { editing: app.open !== null }]}>
    {#if app.open === null}
      <Sidebar />
    {/if}
    <main>
      {#if app.open !== null}
        {#key app.open}
          <Editor id={app.open} />
        {/key}
      {:else if app.view === 'uploads'}
        <Uploads />
      {:else if app.view === 'settings'}
        <Settings />
      {:else}
        {#key app.view}
          <Library favourites={app.view === 'favourites'} />
        {/key}
      {/if}
    </main>
  </div>
{/if}

{#if !app.full}<WindowButtons />{/if}
<Question />
<Snack />

<style>
  .shell {
    display: grid;
    grid-template-columns: 196px minmax(0, 1fr);
    height: 100%;
  }
  .shell.editing {
    grid-template-columns: minmax(0, 1fr);
  }
  main {
    min-width: 0;
    height: 100vh;
  }
  .problem {
    display: grid;
    place-content: center;
    justify-items: center;
    gap: 12px;
    height: 100%;
    padding: 40px;
    text-align: center;
  }
</style>
