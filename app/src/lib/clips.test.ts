// Run with: npm test
import assert from 'node:assert/strict'
import test from 'node:test'
import type { Clip, Live } from './api.ts'
import { gaming, merge } from './clips.ts'

const clip = (id: number, made: number, title = '') => ({ id, made, title }) as Clip

test('a new clip joins the list without touching the others', () => {
  const list = [clip(3, 30), clip(2, 20), clip(1, 10)]
  const next = merge(list, [clip(4, 40)])
  assert.deepEqual(next.map((c) => c.id), [4, 3, 2, 1])
  assert.equal(next[1], list[0], 'the same object as before')
  assert.deepEqual(merge(list, [clip(5, 15), clip(6, 30)]).map((c) => c.id), [6, 3, 2, 5, 1], 'sorted like the library')
  assert.deepEqual(merge(list, [clip(2, 20, 'new')]).map((c) => c.title), ['', 'new', ''], 'a known clip is replaced')
  assert.deepEqual(merge(list, []), list)
})

test('pictures wait for a game, but not for the desktop', () => {
  const live = (game: string | null) => ({ game }) as Live
  assert.equal(gaming(live('Minecraft')), true)
  assert.equal(gaming(live('Desktop')), false)
  assert.equal(gaming(live(null)), false)
  assert.equal(gaming({} as Live), false, 'nothing is known yet')
})
