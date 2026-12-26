// Everything the dashboard can ask the program for.
import { convertFileSrc, invoke } from '@tauri-apps/api/core'

export type Part = { start: number; end: number }
export type Crop = { x: number; y: number; w: number; h: number }
/** A stretch of one sound track, and when it plays in the finished video. */
export type Stretch = Part & { at: number }
/** Without `sounds`, all sound goes with the picture. */
export type Edit = { parts: Part[]; sounds?: Stretch[][]; crop: Crop | null; volumes: number[] }

export type Clip = {
  id: number
  path: string
  title: string
  game: string
  made: number
  seconds: number
  bytes: number
  width: number
  height: number
  fps: number
  tracks: string[]
  favourite: boolean
  edit: Edit | null
}

export type Upload = {
  id: number
  title: string
  provider: 'litterbox' | 'youtube'
  remote: string
  url: string
  visibility: Visibility
  made: number
  expires: number | null
  gone: boolean
  seconds: number
}

export type Visibility = 'unlisted' | 'private' | 'public'
export type Program = { exe: string; name: string }
/** An included game, see crates/game-hook. */
export type HookGame = { name: string; programs: string[]; classes: string[]; titles: string[]; antiCheat: boolean }
export type Choice = { id: string; name: string }
export type Level = { id: string; name: string; height: number; fps: number; mbit: number }
export type Account = { available: boolean; channel: string | null; expired: boolean }

export type Settings = {
  ready: boolean
  folder: string
  level: string
  /** Not picked by hand, so the speed test may change it. */
  autoLevel: boolean
  /** Average Mbit/s of the picture, or null for the usual one of the level. */
  bitrate: number | null
  bufferSecs: number
  onlyGames: boolean
  screen: string | null
  games: Program[]
  ignored: Program[]
  pauseOnBattery: boolean
  allowSoftware: boolean
  /** Only there in a build with the feature "game-hook". */
  hook?: boolean
  hookGames?: HookGame[]
  mic: boolean
  micDevice: string | null
  micGain: number
  soundSource: 'everything' | 'game' | 'separate'
  saveKey: string
  recordKey: string
  muteKey: string
  sound: boolean
  toast: boolean
  autostart: boolean
  theme: 'dark' | 'light' | 'system'
  linkHours: number
  visibility: Visibility
  discordMb: number
  exactCuts: boolean
  /** Deleted clips skip the Recycle Bin. */
  deleteForever: boolean
  window: { width: number; height: number; maximized: boolean }
}

export type Live = {
  state: 'off' | 'waiting' | 'buffering' | 'paused' | 'problem'
  game: string | null
  why: string
  recordingSince: number | null
  muted: boolean
  lowSpace: boolean
  hint: { game: string; level: string } | null
  encoder: string
  hardware: boolean
  size: [number, number, number]
}

export type Job = {
  id: number
  kind: 'export' | 'upload'
  action: string
  title: string
  state: 'waiting' | 'running' | 'done' | 'failed' | 'cancelled'
  step: string
  progress: number
  outcome: { path: string | null; url: string | null; note: string }
  error: string
}

export type Codec = 'h264' | 'hevc' | 'av1' | 'vp9'
export type Preset =
  | { kind: 'original'; exact: boolean }
  | { kind: 'discord'; mb: number }
  | { kind: 'gif'; mb: number | null }
  | { kind: 'small' | 'vertical' | 'audio' }
  | { kind: 'advanced'; format: string; codec: Codec; height: number | null; fps: number | null; quality: 'high' | 'medium' | 'low'; mb: number | null }

export type Plan = {
  parts: Part[]
  crop: Crop | null
  seconds: number
  shape: { width: number; height: number; fps: number }
  format: string
  codec: Codec | null
  kbps: number
  audioKbps: number
  size: number
  limit: number | null
}

export type Film = { path: string; columns: number; count: number; every: number; width: number; height: number }

export type Start = {
  settings: Settings
  keys: boolean[]
  live: Live
  levels: Level[]
  clips: Clip[]
  uploads: Upload[]
  jobs: Job[]
  account: Account
  pictures: string
  canRecordGame: boolean
  hasBattery: boolean
  version: string
}

type Files = { ids?: number[]; file?: string | null }
const files = ({ ids = [], file = null }: Files) => ({ ids, file })

export const api = {
  reveal: () => invoke('reveal'),
  start: () => invoke<Start>('start'),
  screens: () => invoke<Choice[]>('screens'),
  microphones: () => invoke<Choice[]>('microphones'),
  programs: () => invoke<Program[]>('programs'),
  saveSettings: (settings: Settings) => invoke<boolean[]>('save_settings', { settings }),
  pickFolder: () => invoke<string | null>('pick_folder'),

  saveClip: () => invoke('save_clip'),
  toggleRecording: () => invoke('toggle_recording'),
  setPaused: (paused: boolean) => invoke('set_paused', { paused }),
  dismissHint: () => invoke('dismiss_hint'),
  check: (seconds: number) => invoke<{ level: string; comfortable: boolean; hardware: boolean; report: string }>('check_quality', { seconds }),
  saveReport: (report: string) => invoke('save_report', { report }),

  clips: () => invoke<Clip[]>('clips'),
  pictures: (id: number) => invoke('pictures', { id }),
  rename: (id: number, title: string) => invoke<Clip[]>('rename', { id, title }),
  favourite: (ids: number[], on: boolean) => invoke('favourite', { ids, on }),
  remove: (ids: number[], forever: boolean) => invoke<Clip[]>('delete', { ids, forever }),
  copyFiles: (f: Files) => invoke('copy_files', files(f)),
  showInFolder: (f: Files) => invoke('show_in_folder', files(f)),
  drag: (f: Files) => invoke('drag', files(f)),
  openClipsFolder: () => invoke('open_clips_folder'),
  copyText: (value: string) => invoke('copy_text', { value }),
  openUrl: (url: string) => invoke('open_url', { url }),

  openClip: (id: number) => invoke<{ clip: Clip; keyframes: number[] }>('open_clip', { id }),
  film: (id: number) => invoke<Film>('film', { id }),
  waves: (id: number) => invoke<string[]>('waves', { id }),
  saveEdit: (id: number, edit: Edit | null) => invoke('save_edit', { id, edit }),

  plan: (id: number, edit: Edit | null, preset: Preset) => invoke<Plan>('plan_export', { id, edit, preset }),
  codecs: () => invoke<Codec[]>('codecs'),
  export: (ids: number[], edit: Edit | null, preset: Preset, keep = false) => invoke('export', { ids, edit, preset, keep }),
  share: (id: number, edit: Edit | null, exact: boolean, to: { provider: string; title: string; visibility: Visibility; hours: number }) =>
    invoke('share', { id, edit, exact, to }),
  cancelJob: (id: number) => invoke('cancel_job', { id }),
  retryJob: (id: number) => invoke('retry_job', { id }),
  clearJobs: (id: number | null = null) => invoke('clear_jobs', { id }),

  uploads: () => invoke<Upload[]>('uploads'),
  setVisibility: (upload: number, visibility: Visibility) => invoke<Upload[]>('set_visibility', { upload, visibility }),
  deleteUpload: (upload: number) => invoke<Upload[]>('delete_upload', { upload }),
  forgetUpload: (upload: number) => invoke<Upload[]>('forget_upload', { upload }),
  connect: () => invoke<Account>('youtube_connect'),
  cancelConnect: () => invoke('youtube_cancel'),
  disconnect: () => invoke<Account>('youtube_disconnect'),
}

/** Address under which the page can load a local file. */
export const fileUrl = (path: string) => convertFileSrc(path)
