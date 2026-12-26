/** Follows the pointer from a press until it is released, also outside the element. */
export function follow(e: PointerEvent, moved: (dx: number, dy: number, e: PointerEvent) => void, done?: (dragged: boolean) => void) {
  const el = e.currentTarget as HTMLElement
  const { clientX, clientY, pointerId } = e
  let dragged = false
  const move = (m: PointerEvent) => {
    const dx = m.clientX - clientX
    const dy = m.clientY - clientY
    // A click with an unsteady hand is still a click.
    if (!dragged && Math.hypot(dx, dy) < 3) return
    dragged = true
    moved(dx, dy, m)
  }
  const end = () => {
    el.removeEventListener('pointermove', move)
    el.removeEventListener('pointerup', end)
    el.removeEventListener('pointercancel', end)
    done?.(dragged)
  }
  el.setPointerCapture(pointerId)
  el.addEventListener('pointermove', move)
  el.addEventListener('pointerup', end)
  el.addEventListener('pointercancel', end)
}
