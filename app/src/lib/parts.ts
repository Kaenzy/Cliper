// The editor's timeline as plain data: stretches of the clip that play one after another.
// "Source" times count from the start of the clip, "sequence" times from the start of the result.

export type Piece = { id: number; start: number; end: number }

/** Shorter pieces are of no use and hard to grab. */
export const SHORTEST = 0.1

export const long = (p: { start: number; end: number }) => p.end - p.start
export const total = (parts: Piece[]) => parts.reduce((sum, p) => sum + long(p), 0)

/** Sequence time at which a piece begins. */
export const offset = (parts: Piece[], index: number) => total(parts.slice(0, index))

/** The new place of a piece that was dragged this many seconds along the sequence. */
export function landing(parts: Piece[], i: number, by: number): number {
  const start = offset(parts, i) + by
  const end = start + long(parts[i])
  // It passes a neighbour when its leading edge reaches the middle of it, whatever their widths are.
  return parts.filter((q, j) => j !== i && (j < i ? start : end) > offset(parts, j) + long(q) / 2).length
}

/** A stretch that plays without a jump, and when it begins in the sequence. */
export type Run = { start: number; end: number; at: number }

/** What is left to play from a sequence time on. Pieces that continue each other become one. */
export function runs(parts: Piece[], from: number): Run[] {
  const list: Run[] = []
  let at = 0
  for (const p of parts) {
    const skip = Math.max(0, from - at)
    const last = list.at(-1)
    if (last && Math.abs(last.end - p.start) < 0.001) last.end = p.end
    else if (skip < long(p) - 0.001) list.push({ start: p.start + skip, end: p.end, at: at + skip })
    at += long(p)
  }
  return list
}

/** Which piece plays at a sequence time, and where in the clip that is. */
export function locate(parts: Piece[], t: number): { index: number; source: number } {
  let before = 0
  for (let index = 0; index < parts.length; index++) {
    const p = parts[index]
    if (t < before + long(p) || index === parts.length - 1) {
      return { index, source: Math.min(p.end, Math.max(p.start, p.start + t - before)) }
    }
    before += long(p)
  }
  return { index: 0, source: 0 }
}

const newId = (parts: { id: number }[]) => Math.max(0, ...parts.map((p) => p.id)) + 1

/** Cuts the piece under a sequence time in two. Returns the same list if there is nothing to cut. */
export function split(parts: Piece[], t: number): Piece[] {
  const { index, source } = locate(parts, t)
  const p = parts[index]
  if (!p || source - p.start < SHORTEST || p.end - source < SHORTEST) return parts
  return parts.toSpliced(index, 1, { ...p, end: source }, { id: newId(parts), start: source, end: p.end })
}

export const remove = (parts: Piece[], id: number) => (parts.length > 1 ? parts.filter((p) => p.id !== id) : parts)

export function move(parts: Piece[], from: number, to: number): Piece[] {
  if (from === to || !parts[from] || to < 0 || to >= parts.length) return parts
  const rest = parts.toSpliced(from, 1)
  return rest.toSpliced(to, 0, parts[from])
}

/** Moves one edge of a piece to a source time, within the clip and without turning it inside out. */
export function trim(parts: Piece[], id: number, edge: 'start' | 'end', source: number, seconds: number): Piece[] {
  return parts.map((p) => {
    if (p.id !== id) return p
    return edge === 'start'
      ? { ...p, start: Math.min(Math.max(0, source), p.end - SHORTEST) }
      : { ...p, end: Math.max(Math.min(seconds, source), p.start + SHORTEST) }
  })
}

/** True if the list is still the untouched clip. */
export const untouched = (parts: Piece[], seconds: number) => parts.length === 1 && parts[0].start < 0.001 && parts[0].end > seconds - 0.001

// ------------------------------------------------------------------------------------------------
// Sound tracks. Their pieces have a place of their own, and it is silent in between. The picture
// sets the time: whatever changes its length takes the sound along, unless the two are unlinked.

export type Sound = Piece & { at: number }

/** Two moments this close together are the same one. */
const SAME = 0.002
const same = (a: number, b: number) => Math.abs(a - b) < SAME
const stop = (s: Sound) => s.at + long(s)
const middle = (s: Sound) => s.at + long(s) / 2
const inOrder = (lane: Sound[]) => lane.toSorted((a, b) => a.at - b.at)

/** The sound that belongs to the picture. */
export const follow = (parts: Piece[]): Sound[] => runs(parts, 0).map((r, i) => ({ id: i + 1, ...r }))

/** What is left to play of a sound track from a sequence time on. */
export function heard(lane: Sound[], from: number): Run[] {
  const list: Run[] = []
  for (const s of lane) {
    const skip = Math.max(0, from - s.at)
    const last = list.at(-1)
    if (last && Math.abs(last.end - s.start) < 0.001 && Math.abs(last.at + last.end - last.start - s.at) < 0.001) last.end = s.end
    else if (skip < long(s) - 0.001) list.push({ start: s.start + skip, end: s.end, at: s.at + skip })
  }
  return list
}

/** The piece that plays at a sequence time, or -1 if it is silent. */
export const under = (lane: Sound[], t: number) => lane.findIndex((s) => t >= s.at - 1e-6 && t < stop(s) - 1e-6)

/** Cuts a track in two wherever a piece crosses this moment. */
function cutAt(lane: Sound[], t: number, least = SAME): Sound[] {
  const i = lane.findIndex((s) => t - s.at >= least && stop(s) - t >= least)
  if (i < 0) return lane
  const s = lane[i]
  const source = s.start + t - s.at
  return lane.toSpliced(i, 1, { ...s, end: source }, { id: newId(lane), start: source, end: s.end, at: t })
}
export const splitSound = (lane: Sound[], t: number) => cutAt(lane, t, SHORTEST)

/** Undoes cuts at these moments if the sound runs on there. */
function joinAt(lane: Sound[], times: number[]): Sound[] {
  const list: Sound[] = []
  for (const s of lane) {
    const last = list.at(-1)
    if (last && same(stop(last), s.at) && same(last.end, s.start) && times.some((t) => same(t, s.at))) list[list.length - 1] = { ...last, end: s.end }
    else list.push(s)
  }
  return list
}

/** Takes a stretch of time out. What comes later moves up. */
function takeOut(lane: Sound[], a: number, b: number): Sound[] {
  return cutAt(cutAt(lane, a), b)
    .filter((s) => middle(s) < a || middle(s) > b)
    .map((s) => (middle(s) > b ? { ...s, at: s.at - (b - a) } : s))
}

/** Puts silence of this length in. What comes later moves back. */
const makeRoom = (lane: Sound[], t: number, by: number) => cutAt(lane, t).map((s) => (middle(s) > t ? { ...s, at: s.at + by } : s))

/** Removes a piece of the picture together with its sound. */
export function dropPart(parts: Piece[], sounds: Sound[][], index: number): Sound[][] {
  const a = offset(parts, index)
  return sounds.map((lane) => joinAt(takeOut(lane, a, a + long(parts[index])), [a]))
}

/** Moves the sound along when a piece of the picture gets a new place. */
export function movePart(parts: Piece[], sounds: Sound[][], from: number, to: number): Sound[][] {
  const length = long(parts[from])
  const a = offset(parts, from)
  const b = offset(move(parts, from, to), to)
  return sounds.map((lane) => {
    const cut = cutAt(cutAt(lane, a), a + length)
    const taken = cut.filter((s) => middle(s) > a && middle(s) < a + length)
    // Cutting again may hand out a number twice, so the moved pieces get new ones.
    const rest = makeRoom(takeOut(cut, a, a + length), b, length)
    const first = newId([...cut, ...rest])
    const moved = taken.map((s, i) => ({ ...s, id: first + i, at: s.at + b - a }))
    return joinAt(inOrder([...rest, ...moved]), [a, a + length, b, b + length])
  })
}

/** Lets the sound follow when an edge of a picture piece is pulled from `parts` to `next`. */
export function trimPart(parts: Piece[], next: Piece[], sounds: Sound[][], index: number): Sound[][] {
  const [old, now] = [parts[index], next[index]]
  const a = offset(parts, index)
  const b = a + long(old)
  const front = now.start - old.start
  const back = now.end - old.end
  return sounds.map((lane) => {
    if (back < 0) lane = joinAt(takeOut(lane, b + back, b), [b + back])
    if (back > 0) {
      lane = makeRoom(lane, b, back).map((s) => (same(stop(s), b) && same(s.end, old.end) ? { ...s, end: now.end } : s))
      lane = joinAt(lane, [b + back])
    }
    if (front > 0) lane = joinAt(takeOut(lane, a, a + front), [a])
    if (front < 0) {
      lane = makeRoom(lane, a, -front).map((s) => (same(s.at, a - front) && same(s.start, old.start) ? { ...s, start: now.start, at: a } : s))
      lane = joinAt(lane, [a])
    }
    return lane
  })
}

/** Moves one edge of a sound piece. The sound itself stays where it is, up to its neighbours. */
export function trimSound(lane: Sound[], id: number, edge: 'start' | 'end', source: number, seconds: number, limit: number): Sound[] {
  const i = lane.findIndex((s) => s.id === id)
  const s = lane[i]
  if (!s) return lane
  if (edge === 'start') {
    const free = s.at - (i ? stop(lane[i - 1]) : 0)
    const start = Math.min(Math.max(0, s.start - free, source), s.end - SHORTEST)
    return lane.with(i, { ...s, start, at: s.at + start - s.start })
  }
  const free = Math.max(0, (lane[i + 1]?.at ?? Math.max(limit, stop(s))) - stop(s))
  return lane.with(i, { ...s, end: Math.max(Math.min(seconds, s.end + free, source), s.start + SHORTEST) })
}

/**
 * Moves a sound piece to begin at a sequence time. Nothing else moves if there is room for it.
 * If there is none, it changes places with the pieces it was dragged across.
 */
export function slide(lane: Sound[], id: number, to: number, limit: number): Sound[] {
  const i = lane.findIndex((s) => s.id === id)
  const s = lane[i]
  if (!s) return lane
  const length = long(s)
  const rest = lane.toSpliced(i, 1)
  const last = Math.max(limit, ...lane.map(stop))
  const center = Math.min(last, Math.max(0, to + length / 2))
  // The gap below the middle of the piece, or the one on the nearer side of the piece that is there.
  const gap = rest.filter((q) => middle(q) < center).length
  const begin = gap ? stop(rest[gap - 1]) : 0
  const end = rest[gap]?.at ?? last
  if (end - begin >= length - SAME) {
    const at = Math.max(begin, Math.min(end - length, to))
    return Math.abs(at - s.at) < 1e-6 ? lane : inOrder([...rest, { ...s, at }])
  }
  // Like the picture's pieces, it passes a neighbour when its leading edge reaches the middle of it.
  const n = rest.filter((q, k) => (k < i ? to : to + length) > middle(q)).length
  if (n === i) return lane
  if (n > i) {
    const moved = rest.map((q, k) => (k >= i && k < n ? { ...q, at: q.at - length } : q))
    return inOrder([...moved, { ...s, at: stop(moved[n - 1]) }])
  }
  return inOrder([...rest.map((q, k) => (k >= n && k < i ? { ...q, at: q.at + length } : q)), { ...s, at: rest[n].at }])
}

/** Where a sound piece fits its picture, if that part of the picture is still there. */
export function home(parts: Piece[], s: Sound): number | null {
  const i = parts.findIndex((p) => s.start >= p.start - 1e-6 && s.start < p.end)
  return i < 0 ? null : offset(parts, i) + s.start - parts[i].start
}

type Area = { x: number; y: number; w: number; h: number }
export const WHOLE: Area = { x: 0, y: 0, w: 1, h: 1 }

/**
 * The largest crop with the given proportions, as close as possible to the middle of the old one.
 * Crops are fractions of the picture, so the proportions of the picture matter too.
 */
export function cropTo(ratio: number, picture: number, old: Area): Area {
  const w = Math.min(1, ratio / picture)
  const h = Math.min(1, picture / ratio)
  const place = (middle: number, size: number) => Math.min(1 - size, Math.max(0, middle - size / 2))
  return { x: place(old.x + old.w / 2, w), y: place(old.y + old.h / 2, h), w, h }
}

/** Moves an edge or corner of a crop. `shape` keeps the proportions (width / height in fractions). */
export function resize(old: Area, grip: string, dx: number, dy: number, shape: number | null): Area {
  const least = 0.08
  let [left, top, right, bottom] = [old.x, old.y, old.x + old.w, old.y + old.h]
  if (grip.includes('w')) left = Math.min(right - least, Math.max(0, left + dx))
  if (grip.includes('e')) right = Math.max(left + least, Math.min(1, right + dx))
  if (grip.includes('n')) top = Math.min(bottom - least, Math.max(0, top + dy))
  if (grip.includes('s')) bottom = Math.max(top + least, Math.min(1, bottom + dy))
  let [w, h] = [right - left, bottom - top]
  if (shape) {
    // The opposite corner stays where it is, and the area never leaves the picture.
    const roomX = grip.includes('w') ? right : 1 - left
    const roomY = grip.includes('n') ? bottom : 1 - top
    w = Math.min(Math.max(w, h * shape), roomX, roomY * shape)
    h = w / shape
    if (grip.includes('w')) left = right - w
    if (grip.includes('n')) top = bottom - h
  }
  return { x: left, y: top, w, h }
}
