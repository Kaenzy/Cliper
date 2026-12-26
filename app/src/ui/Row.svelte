<!-- One setting: what it is on the left, the control on the right. -->
<script lang="ts">
  import type { Snippet } from 'svelte'

  let { title, text = '', children, below }: { title: string; text?: string; children?: Snippet; below?: Snippet } = $props()
</script>

<div class="row">
  <div class="main">
    <!-- Clicking the text works too. With the keyboard, the switch itself is in reach. -->
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="text" onclick={(e) => e.currentTarget.parentElement?.querySelector<HTMLElement>('[role=switch]')?.click()}>
      <h3>{title}</h3>
      {#if text}<p class="small">{text}</p>{/if}
    </div>
    {@render children?.()}
  </div>
  {@render below?.()}
</div>

<style>
  .row {
    padding: 14px 16px;
  }
  .row + :global(.row) {
    border-top: 1px solid var(--line);
  }
  .main {
    display: flex;
    align-items: center;
    gap: 24px;
    min-height: 34px;
  }
  .text {
    flex: 1;
    min-width: 0;
  }
  h3 {
    font-weight: 500;
  }
  p {
    max-width: 460px;
    color: var(--muted);
  }
</style>
