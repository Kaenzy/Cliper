import { length } from './format.ts'

/** Clip lengths to pick from, in seconds. Anything between the limits can be typed in. */
export const LENGTHS = [15, 30, 60, 120].map((value) => ({ value, label: length(value) }))
export const SHORTEST_CLIP = 5
export const LONGEST_CLIP = 1200

/** Turns typed minutes and seconds into a length that Cliper can keep. */
export function typed(minutes: number, seconds: number): number {
  const sum = Math.round((minutes || 0) * 60 + (seconds || 0))
  return Math.min(LONGEST_CLIP, Math.max(SHORTEST_CLIP, sum))
}
