// What a new clip and a running game mean for the lists. Kept apart from the page, so that it can be tested.
import type { Clip, Live } from './api'

/** Whether a game is open, even if it is minimised right now. A recording of the desktop is not a game. */
export const gaming = (live: Live) => !!live.game && live.game !== 'Desktop'

/** Puts new or changed clips into the list. All others stay the same objects, so the page leaves them alone. */
export function merge(list: Clip[], news: Clip[]): Clip[] {
  const ids = new Set(news.map((c) => c.id))
  return [...news, ...list.filter((c) => !ids.has(c.id))].sort((a, b) => b.made - a.made || b.id - a.id)
}
