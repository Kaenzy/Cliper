// Preview pictures are made when a clip comes into view, one at a time, newest wish first. While a
// game is open they wait, because they would take processor time away from it.
import { api, fileUrl } from './api'
import { gaming } from './clips'
import { app } from './store.svelte'

const wanted: number[] = []
const failed = new Set<number>()
let busy = false

export const picture = (id: number, kind: string) => `${fileUrl(`${app.pictures}\\${id}-${kind}`)}?${app.fresh[id] ?? 0}`

export function need(id: number) {
  if (failed.has(id)) return
  const at = wanted.indexOf(id)
  if (at >= 0) wanted.splice(at, 1)
  wanted.push(id)
  work()
}

async function work() {
  if (busy) return
  busy = true
  while (wanted.length && !gaming(app.live)) {
    const id = wanted.pop()!
    try {
      await api.pictures(id)
      app.fresh[id] = (app.fresh[id] ?? 0) + 1
    } catch (e) {
      if (e === 'playing') {
        // Cliper is recording and another window is in front. Continue when the user comes back.
        wanted.push(id)
        break
      }
      failed.add(id)
    }
  }
  busy = false
}

window.addEventListener('focus', work)
$effect.root(() => {
  $effect(() => {
    if (!gaming(app.live)) work()
  })
})
