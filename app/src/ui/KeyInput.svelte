<!-- Records a hotkey: click, then press the keys. -->
<script lang="ts">
  let { value, change, label, works = true }: { value: string; change: (v: string) => void; label: string; works?: boolean } = $props()
  let listening = $state(false)
  let hint = $state('')

  const named: Record<string, string> = {
    Insert: 'Insert',
    Delete: 'Delete',
    Home: 'Home',
    End: 'End',
    PageUp: 'PageUp',
    PageDown: 'PageDown',
    ArrowLeft: 'Left',
    ArrowRight: 'Right',
    ArrowUp: 'Up',
    ArrowDown: 'Down',
    Pause: 'Pause',
    ScrollLock: 'ScrollLock',
    PrintScreen: 'PrintScreen',
  }

  function press(e: KeyboardEvent) {
    if (!listening) return
    e.preventDefault()
    e.stopPropagation()
    if (e.key === 'Escape') return stop()
    if (e.key === 'Backspace') {
      change('')
      return stop()
    }
    const letter = /^(?:Key|Digit)(.)$/.exec(e.code)?.[1]
    const key = letter ?? (/^F\d+$/.test(e.code) ? e.code : /^Numpad\d$/.test(e.code) ? 'Num' + e.code.at(-1) : named[e.code])
    if (!key) return
    if (letter && !e.ctrlKey && !e.altKey) {
      hint = 'Add Ctrl or Alt'
      return
    }
    change([e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', key].filter(Boolean).join('+'))
    stop()
  }

  function stop() {
    listening = false
    hint = ''
  }
</script>

<div class="key">
  {#if !works && value && !listening}<span class="small taken">Used by another program</span>{/if}
  <button class={['field', { listening }]} aria-label={label} onclick={() => (listening = true)} onkeydown={press} onblur={stop}>
    {listening ? hint || 'Press a key' : value.replaceAll('+', ' + ') || 'None'}
  </button>
</div>

<style>
  .key {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .field {
    min-width: 120px;
    font-weight: 500;
    user-select: none;
  }
  .listening {
    border-color: var(--accent);
    color: var(--accent-text);
  }
  .taken {
    color: var(--red);
  }
</style>
