// What the whole dashboard shares: data from the program, the open page, messages and questions.
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { gaming, merge } from './clips'
import { folderOf, nameOf, place } from './format'
import { api, type Account, type Clip, type Job, type Level, type Live, type Settings, type Upload } from './api'

export type View = 'clips' | 'favourites' | 'uploads' | 'settings'

export const app = $state({
  loaded: false,
  problem: '',
  settings: {} as Settings,
  /** Which of the three hotkeys work. A key can be taken by another program. */
  keys: [true, true, true],
  live: {} as Live,
  levels: [] as Level[],
  clips: [] as Clip[],
  uploads: [] as Upload[],
  jobs: [] as Job[],
  account: {} as Account,
  /** The browser is open for the YouTube sign-in. */
  connecting: false,
  /** Why the last sign-in failed. It stays until the next try, so that nobody can miss it. */
  refused: '',
  pictures: '',
  canRecordGame: true,
  hasBattery: false,
  version: '',

  view: 'clips' as View,
  /** The clip in the editor. */
  open: null as number | null,
  /** Whether that clip fills the screen. */
  full: false,
  /** Counts up when a picture was made, so that the page loads it again. */
  fresh: {} as Record<number, number>,
  /** The current time, refreshed every few seconds for countdowns. */
  now: Date.now(),
})

export async function load() {
  await Promise.all([
    listen<Live>('live', (e) => { app.live = e.payload }),
    listen<Job[]>('jobs', (e) => {
      for (const j of e.payload) {
        const was = app.jobs.find((o) => o.id === j.id)?.state
        if (j.state === was || !was) continue
        if (j.state === 'done') finished(j)
        if (j.state === 'failed') say(`${j.action} failed. ${j.error}`, true)
      }
      app.jobs = e.payload
    }),
    listen<string>('level', (e) => {
      app.settings.level = e.payload
      say(`Picture quality is now ${app.levels.find((l) => l.id === e.payload)?.name}. That's the best for this computer.`)
    }),
    listen<Clip[] | null>('library', (e) => refresh(e.payload)),
    listen('uploads', async () => { app.uploads = await api.uploads() }),
  ])
  try {
    Object.assign(app, await api.start(), { loaded: true })
  } catch (e) {
    app.problem = String(e)
  }
  setInterval(() => {
    app.now = Date.now()
    // The window may be back without anybody having clicked on it.
    if (outdated && !gaming(app.live)) refresh(null)
  }, 5000)
}

/** Shows new clips. Without them, the list is read again. A minimised window waits until somebody looks. */
let outdated = false
let asked = 0
async function refresh(news: Clip[] | null) {
  const hidden = await getCurrentWindow().isMinimized()
  if (news && !hidden && !outdated) {
    app.clips = merge(app.clips, news)
    return
  }
  outdated = true
  if (hidden) return
  // Another clip may be saved while the list is on its way. Then only the later list is complete.
  const mine = ++asked
  const clips = await api.clips()
  if (mine !== asked) return
  app.clips = clips
  outdated = false
}
window.addEventListener('focus', () => outdated && refresh(null))

/** Stores changed settings at once. Several quick changes are sent one after another. */
let queue = Promise.resolve()
export function change(patch: Partial<Settings>): Promise<void> {
  const before = { ...app.settings }
  Object.assign(app.settings, patch)
  queue = queue.then(async () => {
    try {
      app.keys = await api.saveSettings($state.snapshot(app.settings))
    } catch (e) {
      Object.assign(app.settings, before)
      fail(e)
    }
  })
  return queue
}

// ------------------------------------------------------------------------------------------------
// Short messages at the bottom

type Action = { label: string; run: () => void }
type Snack = { text: string; bad: boolean; detail?: string; action?: Action }
export const snack = $state({ current: null as Snack | null })
let timer = 0

export function say(text: string, bad = false) {
  clearTimeout(timer)
  snack.current = { text, bad }
  timer = window.setTimeout(() => (snack.current = null), bad ? 7000 : 2600)
}

/** Says where an exported file is, and leads there. */
function finished({ action, outcome }: Job) {
  const { path, note } = outcome
  if (!path) return say(note)
  clearTimeout(timer)
  const text = action === 'Save' ? 'New clip saved. It is in your library.' : note.includes('copied') ? `${action} is ready. Paste it into Discord with Ctrl+V.` : `${action} is ready`
  const show = () => void attempt(() => api.showInFolder({ file: path }))
  snack.current = { text, bad: false, detail: `${nameOf(path)}  in  ${place(folderOf(path))}`, action: { label: 'Show in folder', run: show } }
  timer = window.setTimeout(() => (snack.current = null), 9000)
}

/** Shows what went wrong. A cancelled action is not worth a message. */
export function fail(e: unknown) {
  if (String(e) !== 'Cancelled') say(String(e), true)
}

/** Runs something and reports how it went. */
export async function attempt(work: () => Promise<unknown>, done = '') {
  try {
    await work()
    if (done) say(done)
    return true
  } catch (e) {
    fail(e)
    return false
  }
}

// ------------------------------------------------------------------------------------------------
// YouTube

export async function connect() {
  app.connecting = true
  app.refused = ''
  try {
    app.account = await api.connect()
    say(`Connected to ${app.account.channel}`)
  } catch (e) {
    if (String(e) !== 'Cancelled') app.refused = String(e)
  }
  app.connecting = false
}

// ------------------------------------------------------------------------------------------------
// Questions

/** What is `final` cannot be taken back, so pressing Enter must not be enough. */
export type Question = { title: string; text: string; action: string; danger?: boolean; final?: boolean }
export const question = $state({ current: null as Question | null, answer: (_: boolean) => {} })

export const ask = (q: Question) =>
  new Promise<boolean>((resolve) => {
    question.current = q
    question.answer = (yes) => {
      question.current = null
      resolve(yes)
    }
  })

// ------------------------------------------------------------------------------------------------
// Clips

/** Bytes per second at this level, sound included. */
export const rate = (l: Level) => ((app.settings.bitrate ?? l.mbit) * 1e6 + 160_000) / 8

export const label = (c: Clip) => c.title || c.game || 'Clip'

export async function remove(clips: Clip[]): Promise<boolean> {
  const many = clips.length > 1
  const forever = app.settings.deleteForever
  const yes = await ask({
    title: many ? `Delete ${clips.length} clips${forever ? ' for good' : ''}?` : `Delete “${label(clips[0])}”${forever ? ' for good' : ''}?`,
    text: forever
      ? `${many ? 'They are' : 'It is'} gone from this computer and you can't get ${many ? 'them' : 'it'} back. Shared links are not affected.`
      : `${many ? 'They move' : 'It moves'} to the Recycle Bin, so you can still get ${many ? 'them' : 'it'} back. Shared links are not affected.`,
    action: forever ? 'Delete for good' : 'Delete',
    danger: true,
    final: forever,
  })
  if (!yes) return false
  return attempt(async () => { app.clips = await api.remove(clips.map((c) => c.id), forever) }, many ? `${clips.length} clips deleted` : 'Clip deleted')
}

export function star(clips: Clip[], on = !clips.every((c) => c.favourite)) {
  const ids = clips.map((c) => c.id)
  for (const c of app.clips) if (ids.includes(c.id)) c.favourite = on
  api.favourite(ids, on).catch(fail)
}
