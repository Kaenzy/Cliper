// Numbers and dates as people read them.

/** 1:05, 12:30 or 1:02:03 */
export function duration(seconds: number): string {
  const s = Math.max(0, Math.round(seconds))
  const two = (n: number) => String(n).padStart(2, '0')
  const h = Math.floor(s / 3600)
  return h ? `${h}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`
}

/** 0:12.34, for exact positions */
export function position(seconds: number): string {
  const c = Math.max(0, Math.round(seconds * 100))
  return `${Math.floor(c / 6000)}:${String(Math.floor(c / 100) % 60).padStart(2, '0')}.${String(c % 100).padStart(2, '0')}`
}

export function size(bytes: number): string {
  const mb = bytes / 1e6
  if (mb < 0.1) return `${Math.max(1, Math.round(bytes / 1e3))} KB`
  if (mb < 10) return `${mb.toFixed(1)} MB`
  return mb < 1000 ? `${Math.round(mb)} MB` : `${(mb / 1000).toFixed(1)} GB`
}

/** 30 s, 2 min, 1:30 min */
export function length(seconds: number): string {
  if (seconds < 60) return `${seconds} s`
  return seconds % 60 ? `${duration(seconds)} min` : `${seconds / 60} min`
}

/** Where a file is, as Windows shows it: Videos › Cliper › Exports */
export function place(folder: string): string {
  const steps = folder.replace(/^[a-z]:\\users\\[^\\]+\\/i, '').split('\\').filter(Boolean)
  return (steps.length > 4 ? [steps[0], '…', ...steps.slice(-2)] : steps).join(' › ')
}
export const folderOf = (path: string) => path.slice(0, path.lastIndexOf('\\'))
export const nameOf = (path: string) => path.slice(path.lastIndexOf('\\') + 1)

const clock = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' })
const thisYear = new Intl.DateTimeFormat('en-GB', { weekday: 'long', day: 'numeric', month: 'long' })
const otherYear = new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'long', year: 'numeric' })

export const time = (ms: number) => clock.format(ms)

export function day(ms: number, now = Date.now()): string {
  const midnight = (t: number) => new Date(t).setHours(0, 0, 0, 0)
  const days = Math.round((midnight(now) - midnight(ms)) / 86_400_000)
  if (days === 0) return 'Today'
  if (days === 1) return 'Yesterday'
  return new Date(ms).getFullYear() === new Date(now).getFullYear() ? thisYear.format(ms) : otherYear.format(ms)
}

/** 2 days, 5 hours, 12 minutes */
export function remaining(ms: number): string {
  const say = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`
  const minutes = Math.ceil(ms / 60_000)
  if (minutes < 60) return say(Math.max(1, minutes), 'minute')
  const hours = Math.round(minutes / 60)
  return hours < 48 ? say(hours, 'hour') : say(Math.round(hours / 24), 'day')
}
