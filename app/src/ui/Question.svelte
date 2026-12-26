<script lang="ts">
  import { question } from '../lib/store.svelte'

  let box = $state<HTMLDialogElement>()
  let action = $state<HTMLButtonElement>()
  const q = $derived(question.current)
  $effect(() => {
    if (!q) return
    // This puts the focus on "Cancel".
    box?.showModal()
    if (!q.final) action?.focus()
  })
</script>

{#if q}
  <dialog bind:this={box} onclose={() => question.answer(false)} onpointerdown={(e) => e.target === box && question.answer(false)}>
    <div>
      <h2>{q.title}</h2>
      <p class="note">{q.text}</p>
      <footer>
        <button class="btn" onclick={() => question.answer(false)}>Cancel</button>
        <button class={['btn primary', { danger: q.danger }]} bind:this={action} onclick={() => question.answer(true)}>{q.action}</button>
      </footer>
    </div>
  </dialog>
{/if}

<style>
  dialog {
    margin: auto;
    padding: 0;
    width: 400px;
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
  div {
    padding: 20px;
  }
  p {
    margin-top: 8px;
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 20px;
  }
</style>
