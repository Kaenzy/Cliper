<script lang="ts">
  import { CircleAlert, X } from '@lucide/svelte'
  import { snack } from '../lib/store.svelte'
</script>

{#if snack.current}
  {#key snack.current}
    <div class="snack" role="status">
      {#if snack.current.bad}<CircleAlert size={16} color="var(--red)" />{/if}
      <span>{snack.current.text}{#if snack.current.detail}<small class="cut">{snack.current.detail}</small>{/if}</span>
      {#if snack.current.action}
        <button class="btn small primary" onclick={snack.current.action.run}>{snack.current.action.label}</button>
      {/if}
      {#if snack.current.bad || snack.current.action}
        <button class="icon" aria-label="Close" onclick={() => (snack.current = null)}><X size={14} /></button>
      {/if}
    </div>
  {/key}
{/if}

<style>
  .snack {
    position: fixed;
    z-index: 50;
    left: 50%;
    bottom: 24px;
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: min(620px, 100vw - 32px);
    min-height: 40px;
    padding: 9px 16px;
    border: 1px solid var(--line-strong);
    border-radius: 10px;
    background: var(--raised);
    box-shadow: var(--shadow);
    transform: translateX(-50%);
    animation: rise var(--fast);
  }
  span {
    min-width: 0;
  }
  small {
    display: block;
    color: var(--muted);
    font-size: var(--small);
    line-height: 17px;
  }
  .btn {
    flex: none;
    margin-left: 8px;
  }
  .icon {
    flex: none;
    width: 22px;
    height: 22px;
    margin-right: -8px;
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translate(-50%, 6px);
    }
  }
</style>
