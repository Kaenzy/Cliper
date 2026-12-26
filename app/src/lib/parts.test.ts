// Run with: npm test
import assert from 'node:assert/strict'
import test from 'node:test'
import { typed } from './lengths.ts'
import { day, duration, folderOf, length, nameOf, place, position, remaining, size } from './format.ts'
import {
  cropTo, dropPart, follow, heard, home, landing, locate, move, movePart, offset, remove, resize, runs, slide, split, splitSound, total, trim, trimPart, trimSound, under, untouched, WHOLE,
  type Piece, type Sound,
} from './parts.ts'

const clip: Piece[] = [{ id: 1, start: 0, end: 30 }]

test('splitting keeps every moment exactly once', () => {
  const three = split(split(clip, 10), 25)
  assert.deepEqual(three.map((p) => [p.start, p.end]), [[0, 10], [10, 25], [25, 30]])
  assert.equal(new Set(three.map((p) => p.id)).size, 3)
  assert.equal(total(three), 30)
  assert.equal(split(clip, 0), clip, 'nothing to cut at the very start')
  assert.equal(split(clip, 30), clip)
})

test('positions follow the new order', () => {
  const swapped = move(split(clip, 10), 1, 0) // 10–30, then 0–10
  assert.deepEqual(locate(swapped, 0), { index: 0, source: 10 })
  assert.deepEqual(locate(swapped, 19.5), { index: 0, source: 29.5 })
  assert.deepEqual(locate(swapped, 20), { index: 1, source: 0 })
  assert.deepEqual(locate(swapped, 99), { index: 1, source: 10 })
  assert.equal(offset(swapped, 1), 20)
  assert.equal(move(swapped, 0, 5), swapped)
})

test('a dragged piece passes its neighbours with its leading edge', () => {
  const three = split(split(clip, 5), 12) // 5, 7 and 18 seconds long
  assert.equal(landing(three, 2, 0), 2)
  assert.equal(landing(three, 2, -3), 2)
  assert.equal(landing(three, 2, -4), 1)
  assert.equal(landing(three, 2, -10), 0)
  assert.equal(landing(three, 0, 3), 0)
  assert.equal(landing(three, 0, 4), 1)
  assert.equal(landing(three, 0, 17), 2)
})

test('playback only jumps where the clip really does', () => {
  assert.deepEqual(runs(split(clip, 10), 0), [{ start: 0, end: 30, at: 0 }])
  assert.deepEqual(runs(split(clip, 10), 12), [{ start: 12, end: 30, at: 12 }])
  const swapped = move(split(clip, 10), 1, 0) // 10–30, then 0–10
  assert.deepEqual(runs(swapped, 0), [{ start: 10, end: 30, at: 0 }, { start: 0, end: 10, at: 20 }])
  assert.deepEqual(runs(swapped, 25), [{ start: 5, end: 10, at: 25 }])
  assert.deepEqual(runs(swapped, 30), [])
})

test('trimming stays inside the clip', () => {
  assert.equal(trim(clip, 1, 'start', -5, 30)[0].start, 0)
  assert.equal(trim(clip, 1, 'end', 99, 30)[0].end, 30)
  assert.ok(trim(clip, 1, 'start', 50, 30)[0].start < 30)
  assert.ok(untouched(clip, 30) && !untouched(trim(clip, 1, 'start', 1, 30), 30))
})

test('the last piece cannot be removed', () => {
  assert.equal(remove(clip, 1), clip)
  assert.equal(remove(split(clip, 5), 1).length, 1)
})

test('crops keep their proportions and stay inside the picture', () => {
  const near = (a: object, b: object) => Object.entries(b).forEach(([k, v]) => assert.ok(Math.abs((a as Record<string, number>)[k] - v) < 1e-9, `${k} of ${JSON.stringify(a)}`))
  const wide = 16 / 9
  near(cropTo(1, wide, WHOLE), { x: 0.21875, y: 0, w: 0.5625, h: 1 })
  near(cropTo(9 / 16, wide, { x: 0.9, y: 0, w: 0.1, h: 1 }), { w: 0.31640625, x: 1 - 0.31640625, h: 1 })
  near(cropTo(wide, wide, WHOLE), WHOLE)
  near(resize(WHOLE, 'e', -0.5, 0, null), { x: 0, w: 0.5, h: 1 })
  near(resize(WHOLE, 'e', 5, 0, null), WHOLE)
  // A square in a 16:9 picture, pulled far beyond the corner.
  const square = resize({ x: 0.2, y: 0.2, w: 0.1, h: 0.1 * wide }, 'se', 2, 2, 1 / wide)
  assert.ok(Math.abs(square.w / square.h - 1 / wide) < 1e-9 && square.x === 0.2 && square.y + square.h <= 1 + 1e-9 && square.x + square.w <= 1)
})

test('any clip length can be typed in', () => {
  assert.deepEqual([typed(1, 30), typed(0, 90), typed(0, 45), typed(NaN, 20)], [90, 90, 45, 20])
  assert.deepEqual([typed(0, 0), typed(0, 2), typed(99, 0)], [5, 5, 1200])
})

test('numbers read naturally', () => {
  assert.deepEqual([duration(5), duration(65), duration(3723)], ['0:05', '1:05', '1:02:03'])
  assert.deepEqual([position(12.345), position(59.999), position(60)], ['0:12.35', '1:00.00', '1:00.00'])
  assert.deepEqual([size(48e3), size(4.2e6), size(67e6), size(2.4e9)], ['48 KB', '4.2 MB', '67 MB', '2.4 GB'])
  assert.deepEqual([length(30), length(90), length(120)], ['30 s', '1:30 min', '2 min'])
  assert.deepEqual([remaining(30_000), remaining(3_600_000), remaining(70 * 3_600_000)], ['1 minute', '1 hour', '3 days'])
  const now = new Date(2026, 5, 10, 0, 30).getTime()
  assert.deepEqual([day(now, now), day(now - 3_600_000, now), day(now - 40 * 3_600_000, now)], ['Today', 'Yesterday', 'Monday 8 June'])
})

test('folders read like in Windows', () => {
  const file = 'C:\\Users\\Some One\\Videos\\Cliper\\Exports\\Game (GIF).gif'
  assert.equal(nameOf(file), 'Game (GIF).gif')
  assert.equal(place(folderOf(file)), 'Videos › Cliper › Exports')
  assert.equal(place('D:\\Clips\\Exports'), 'D: › Clips › Exports')
  assert.equal(place('D:\\a\\b\\c\\d\\Exports'), 'D: › … › d › Exports')
})

// ----- Sound tracks

const show = (lane: Sound[]) => lane.map((s) => [s.at, s.start, s.end].map((n) => Math.round(n * 1000) / 1000))
const lane = (...list: [at: number, start: number, end: number][]): Sound[] => list.map(([at, start, end], i) => ({ id: i + 1, at, start, end }))

test('splitting a sound track leaves the picture alone', () => {
  const mic = splitSound(follow(clip), 10)
  assert.deepEqual(show(mic), [[0, 0, 10], [10, 10, 30]])
  assert.deepEqual(heard(mic, 0), [{ start: 0, end: 30, at: 0 }], 'and nothing sounds different')
  assert.equal(splitSound(mic, 10), mic)
  const gap = mic.filter((s) => s.id !== 1)
  assert.equal(splitSound(gap, 5), gap, 'nothing to cut in the silence')
  assert.deepEqual([under(gap, 5), under(gap, 10), under(gap, 30)], [-1, 0, -1])
  assert.deepEqual(heard(gap, 4), [{ start: 10, end: 30, at: 10 }])
  assert.deepEqual(heard(gap, 12), [{ start: 12, end: 30, at: 12 }])
})

test('the sound goes along when the picture is cut, moved or trimmed', () => {
  const three = split(split(clip, 10), 20)
  const whole = follow(clip)
  assert.deepEqual(show(dropPart(three, [whole], 1)[0]), [[0, 0, 10], [10, 20, 30]])
  assert.deepEqual(show(dropPart(three, [whole], 0)[0]), [[0, 10, 30]])
  // Every way of moving gives exactly the sound of the new picture, and moving back restores it.
  for (let from = 0; from < 3; from++) {
    for (let to = 0; to < 3; to++) {
      const next = move(three, from, to)
      const [moved] = movePart(three, [whole], from, to)
      assert.deepEqual(show(moved), show(follow(next)), `${from} to ${to}`)
      assert.equal(new Set(moved.map((s) => s.id)).size, moved.length)
      assert.deepEqual(show(movePart(next, [moved], to, from)[0]), [[0, 0, 30]])
    }
  }
  for (const [edge, to] of [['start', 13], ['start', 4], ['end', 16], ['end', 24]] as const) {
    const next = trim(three, 2, edge, to, 30)
    const [there] = trimPart(three, next, [whole], 1)
    assert.deepEqual(show(there), show(follow(next)), `${edge} to ${to}`)
    assert.deepEqual(show(trimPart(next, three, [there], 1)[0]), [[0, 0, 30]], `${edge} back from ${to}`)
  }
})

test('silence and moved sounds keep their place in the picture', () => {
  const two = split(clip, 10)
  const mic = lane([2, 2, 5], [12, 12, 14], [20, 0, 2])
  assert.deepEqual(show(dropPart(two, [mic], 0)[0]), [[2, 12, 14], [10, 0, 2]])
  assert.deepEqual(show(movePart(two, [mic], 0, 1)[0]), [[2, 12, 14], [10, 0, 2], [22, 2, 5]])
  const shorter = trim(two, 1, 'end', 4, 30)
  assert.deepEqual(show(trimPart(two, shorter, [mic], 0)[0]), [[2, 2, 4], [6, 12, 14], [14, 0, 2]])
})

test('trimming a sound stops at its neighbours', () => {
  const mic = lane([0, 0, 10], [12, 12, 20])
  assert.deepEqual(show(trimSound(mic, 1, 'end', 6, 30, 30)), [[0, 0, 6], [12, 12, 20]])
  assert.deepEqual(show(trimSound(mic, 1, 'end', 25, 30, 30)), [[0, 0, 12], [12, 12, 20]])
  assert.deepEqual(show(trimSound(mic, 2, 'start', 3, 30, 30)), [[0, 0, 10], [10, 10, 20]])
  assert.deepEqual(show(trimSound(mic, 2, 'start', 15, 30, 30)), [[0, 0, 10], [15, 15, 20]])
  assert.deepEqual(show(trimSound(mic, 2, 'end', 40, 30, 25)), [[0, 0, 10], [12, 12, 25]])
})

test('a sound piece moves freely where there is room', () => {
  const mic = lane([0, 0, 5], [10, 10, 14], [20, 20, 30])
  assert.deepEqual(show(slide(mic, 2, 12, 30)), [[0, 0, 5], [12, 10, 14], [20, 20, 30]])
  assert.deepEqual(show(slide(mic, 2, 17, 30)), [[0, 0, 5], [16, 10, 14], [20, 20, 30]], 'stops at the neighbour')
  assert.deepEqual(show(slide(mic, 1, 15, 30)), [[10, 10, 14], [15, 0, 5], [20, 20, 30]], 'jumps over a piece')
  assert.deepEqual(show(slide(mic, 2, -5, 30)), [[0, 10, 14], [4, 0, 5], [20, 20, 30]], 'no room, so they swap')
  const full = follow(clip).flatMap(() => lane([0, 0, 5], [5, 5, 12], [12, 12, 30]))
  assert.deepEqual(show(slide(full, 1, 8, 30)), [[0, 5, 12], [7, 0, 5], [12, 12, 30]])
  assert.deepEqual(show(slide(full, 3, -3, 30)), [[0, 12, 30], [18, 0, 5], [23, 5, 12]])
  assert.equal(slide(full, 2, 5.5, 30), full)
  for (let to = -10; to < 40; to += 0.7) {
    for (const id of [1, 2, 3]) {
      const next = slide(mic, id, to, 30)
      assert.equal(total(next), total(mic))
      for (let i = 1; i < 3; i++) assert.ok(next[i].at >= next[i - 1].at + next[i - 1].end - next[i - 1].start - 0.003, `${id} to ${to}: ${JSON.stringify(show(next))}`)
      assert.ok(next[0].at >= 0 && next[2].at + next[2].end - next[2].start <= 30.001)
    }
  }
})

test('a moved sound finds the way back to its picture', () => {
  const swapped = move(split(clip, 10), 1, 0) // 10–30, then 0–10
  assert.equal(home(swapped, { id: 1, start: 12, end: 13, at: 0 }), 2)
  assert.equal(home(swapped, { id: 1, start: 3, end: 5, at: 0 }), 23)
  assert.equal(home([{ id: 1, start: 5, end: 9 }], { id: 1, start: 3, end: 5, at: 0 }), null)
})
