<script lang="ts">
  let { size = 20 }: { size?: number } = $props()
</script>

<svg width={size} height={size} viewBox="0 0 32 32" fill="none" aria-hidden="true">
  <path d="M25.4 8.6a12 12 0 1 0 0 14.8" stroke="var(--accent)" stroke-width="4.4" stroke-linecap="round" />
  <path d="M13 11.4v9.2l7.6-4.6z" fill="var(--text)" stroke="var(--text)" stroke-width="1.6" stroke-linejoin="round" />
</svg>
