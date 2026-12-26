// Plays an edited clip: pieces in any order, and every sound track with its own volume.
//
// Picture and sound are decoded here (Mediabunny, WebCodecs) and placed on the clock of the sound
// card. That way cuts have no gaps, the tracks cannot drift apart, and the picture shows exactly
// the frame that will be in the exported file.
import { AudioBufferSink, CustomSource, Input, MP4, VideoSampleSink, type VideoSample } from 'mediabunny'
import { heard, locate, runs, total, type Piece, type Run, type Sound } from './parts'

type Picture = { sample: VideoSample; at: number }

/** Clips are recorded at this rate. Resampling small buffers one by one would click. */
const RATE = 48000
/** Sound is decoded this far ahead. */
const AHEAD = 0.8
/** This much sound is ready before the clock starts, so that a busy computer keeps up. */
const READY = 0.25
/** AAC needs the packets before a position to decode it cleanly. */
const WARM_UP = 0.05
/** Softens hard cuts in the sound, just like the export does. */
const FADE = 0.004

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms))

/** Reads a part of a local file. Windows hands it out in pieces of up to one megabyte. */
async function read(url: string, start: number, end: number): Promise<Uint8Array> {
  const all = new Uint8Array(end - start)
  for (let at = start; at < end; ) {
    const answer = await fetch(url, { headers: { Range: `bytes=${at}-${end - 1}` } })
    const bytes = answer.status === 206 ? new Uint8Array(await answer.arrayBuffer()) : new Uint8Array()
    if (!bytes.length) throw new Error('The file is no longer there.')
    all.set(bytes, at - start)
    at += bytes.length
  }
  return all
}

export class Player {
  /** Position in the finished video, in seconds. */
  time = $state(0)
  playing = $state(false)
  /** True as soon as there is a picture. */
  ready = $state(false)
  problem = $state('')
  /** How loud the user listens. This never changes the clip. */
  loudness = $state(Number(localStorage.getItem('loudness') ?? 1))

  readonly canvas = document.createElement('canvas')
  #paper = this.canvas.getContext('2d', { alpha: false })!
  readonly audio = new AudioContext({ latencyHint: 'playback', sampleRate: RATE })
  /** Everything the user hears passes through here. */
  readonly master = this.audio.createGain()

  #input: Input | null = null
  #video: VideoSampleSink | null = null
  #tracks: { sink: AudioBufferSink; gain: GainNode }[] = []
  #parts: Piece[] = []
  #sounds: Sound[][] = []
  #volumes: number[] = []
  #frame = 1 / 60

  /** Goes up whenever running work becomes outdated. */
  #run = 0
  /** Time on the audio clock at which the finished video begins. */
  #origin = 0
  #queue: Picture[] = []
  #room: (() => void) | null = null
  #nodes = new Set<AudioBufferSourceNode>()
  #loop = 0
  #wish: number | null = null
  #looking = false

  constructor() {
    this.audio.suspend()
    // Loud tracks together can exceed the maximum. The export limits them, so the preview does too.
    const limiter = new DynamicsCompressorNode(this.audio, { threshold: -1, knee: 0, ratio: 20, attack: 0.001, release: 0.06 })
    // Takes back the gain that browsers add behind a compressor.
    const level = new GainNode(this.audio, { gain: 10 ** (-0.57 / 20) })
    this.master.connect(limiter).connect(level).connect(this.audio.destination)
  }

  /** Opens a file. Call it again when the file has moved; everything else stays. */
  async load(url: string, bytes: number, fps: number) {
    this.pause()
    this.#input?.dispose()
    this.#frame = 1 / Math.max(1, fps)
    const source = new CustomSource({ getSize: () => bytes, read: (a, b) => read(url, a, b), prefetchProfile: 'network', maxCacheSize: 48 << 20 })
    this.#input = new Input({ source, formats: [MP4] })
    const [video, audio] = await Promise.all([this.#input.getPrimaryVideoTrack(), this.#input.getAudioTracks()])
    if (!video || !(await video.canDecode())) throw new Error('Windows cannot play this kind of video.')
    this.canvas.width = await video.getDisplayWidth()
    this.canvas.height = await video.getDisplayHeight()
    this.#video = new VideoSampleSink(video)
    for (const s of this.#tracks) s.gain.disconnect()
    // The first of several tracks is a mix of the others, for programs that play only one.
    this.#tracks = audio.slice(audio.length > 1 ? 1 : 0).map((track) => {
      const gain = this.audio.createGain()
      gain.connect(this.master)
      return { sink: new AudioBufferSink(track), gain }
    })
    this.#mix(true)
  }

  /** Takes over a changed edit. What is on screen stays; call `seek` if it should not. */
  update(parts: Piece[], sounds: Sound[][], volumes: number[]) {
    const plays = (p: Piece[], s: Sound[][]) => JSON.stringify([runs(p, 0), s.map((lane) => heard(lane, 0))])
    const same = plays(parts, sounds) === plays(this.#parts, this.#sounds)
    this.#parts = parts
    this.#sounds = sounds
    this.#volumes = volumes
    this.time = Math.min(this.time, total(parts))
    this.#mix()
    if (this.playing && !same) this.#start()
  }

  async toggle() {
    if (this.playing) this.pause()
    else await this.play()
  }

  async play() {
    if (this.playing || !this.#video || !this.#parts.length) return
    if (this.time > total(this.#parts) - this.#frame) this.time = 0
    this.playing = true
    await this.#start()
  }

  pause() {
    if (!this.playing) return
    this.playing = false
    this.#stop()
    // An idle sound card costs nothing.
    this.audio.suspend()
  }

  seek(time: number) {
    this.time = Math.min(Math.max(0, time), total(this.#parts))
    if (this.playing) this.#start()
    else {
      const { index, source } = locate(this.#parts, this.time)
      const p = this.#parts[index]
      if (p) this.peek(Math.min(source, p.end - this.#frame / 2))
    }
  }

  /** Shows a moment of the original clip without moving the position. */
  async peek(source: number) {
    // Only the newest wish counts, so that dragging stays quick on a slow computer.
    // A hair later than asked, so that rounding never shows the frame before.
    this.#wish = source + 0.0005
    if (this.#looking) return
    this.#looking = true
    try {
      while (this.#wish !== null && this.#video) {
        const at = this.#wish
        this.#wish = null
        const sample = await this.#video.getSample(at)
        if (sample && !this.playing) this.#draw(sample)
        sample?.close()
      }
    } catch (e) {
      this.#fail(e)
    }
    this.#looking = false
  }

  step(frames: number) {
    this.pause()
    this.seek((Math.round(this.time / this.#frame) + frames) * this.#frame)
  }

  listen(loudness: number) {
    this.loudness = loudness
    localStorage.setItem('loudness', String(loudness))
    this.#mix()
  }

  close() {
    this.pause()
    this.#run++
    this.#video = null
    this.#input?.dispose()
    this.audio.close()
  }

  // ----- Playing

  #stop() {
    this.#run++
    cancelAnimationFrame(this.#loop)
    for (const n of this.#nodes) n.stop()
    this.#nodes.clear()
    for (const p of this.#queue) p.sample.close()
    this.#queue = []
    this.#room?.()
  }

  /** Starts at the current position. The clock begins to run once picture and sound are decoded. */
  async #start() {
    this.#stop()
    const run = this.#run
    const list = runs(this.#parts, this.time)
    const go = Promise.withResolvers<void>()
    try {
      const pictures = Promise.withResolvers<void>()
      this.#watch(run, this.#pump(run, list, pictures.resolve))
      const sounds = this.#tracks.map((s, i) => {
        const first = Promise.withResolvers<void>()
        this.#watch(run, this.#feed(run, s, heard(this.#sounds[i] ?? [], this.time), first.resolve, go.promise))
        return first.promise
      })
      await Promise.all([this.audio.resume(), pictures.promise, ...sounds])
      if (run !== this.#run) return
      // On a whole sample, so that every buffer joins the one before without a seam.
      this.#origin = Math.round((this.audio.currentTime + 0.03 - this.time) * RATE) / RATE
      this.#tick()
    } finally {
      go.resolve()
    }
  }

  #watch(run: number, work: Promise<void>) {
    work.catch((e) => run === this.#run && this.#fail(e))
  }

  #fail(e: unknown) {
    if (!this.#video) return
    this.pause()
    this.problem = e instanceof Error ? e.message : String(e)
  }

  /** What the user hears right now, on the audio clock. */
  #heard() {
    const { contextTime = 0, performanceTime = 0 } = this.audio.getOutputTimestamp()
    if (!performanceTime) return this.audio.currentTime
    return Math.min(this.audio.currentTime, contextTime + (performance.now() - performanceTime) / 1000)
  }

  #tick = () => {
    if (!this.playing) return
    const now = this.#heard() - this.#origin
    let shown: Picture | undefined
    // If decoding was late, skip to the newest picture that is due.
    while (this.#queue.length && this.#queue[0].at <= now + this.#frame / 4) {
      shown?.sample.close()
      shown = this.#queue.shift()
    }
    if (shown) {
      this.#draw(shown.sample)
      shown.sample.close()
      this.#room?.()
    }
    this.time = Math.min(total(this.#parts), Math.max(this.time, now))
    if (now >= total(this.#parts)) return this.pause()
    this.#loop = requestAnimationFrame(this.#tick)
  }

  /** Keeps a few decoded pictures ready. */
  async #pump(run: number, list: Run[], started: () => void) {
    // The next run is opened early, so that a cut does not have to wait for its first picture.
    type Open = { pictures: AsyncGenerator<VideoSample>; first: Promise<IteratorResult<VideoSample>> }
    const open = (r: Run | undefined): Open | null => {
      if (!r || !this.#video) return null
      const pictures = this.#video.samples(r.start + 0.0005, r.end - this.#frame / 4)
      return { pictures, first: pictures.next() }
    }
    const close = (o: Open | null) => {
      o?.first.then((f) => f.value?.close()).catch(() => {})
      o?.pictures.return(undefined).catch(() => {})
    }
    let current = open(list[0])
    let next: Open | null = null
    try {
      for (const [i, r] of list.entries()) {
        if (!current) break
        next = open(list[i + 1])
        for (let f = await current.first; !f.done; f = await current.pictures.next()) {
          if (run !== this.#run) return f.value.close()
          this.#queue.push({ sample: f.value, at: r.at + Math.max(0, f.value.timestamp - r.start) })
          started()
          while (this.#queue.length >= 5 && run === this.#run) await new Promise<void>((done) => (this.#room = done))
        }
        if (run !== this.#run) return
        current = next
        next = null
      }
    } finally {
      started()
      if (current) current.pictures.return(undefined).catch(() => {})
      close(next)
    }
  }

  /** Places one sound track on the clock, a little ahead of time. */
  async #feed(run: number, { sink, gain }: { sink: AudioBufferSink; gain: GainNode }, list: Run[], started: () => void, go: Promise<void>) {
    let early: (() => void)[] | null = []
    const begin = async () => {
      started()
      await go
      if (run === this.#run) for (const place of early!) place()
      early = null
    }
    try {
      for (const r of list) {
        const edge = this.audio.createGain()
        edge.connect(gain)
        for await (const { buffer, timestamp, duration } of sink.buffers(Math.max(0, r.start - WARM_UP), r.end)) {
          if (run !== this.#run) return
          const from = Math.max(timestamp, r.start)
          const length = Math.min(timestamp + duration, r.end) - from
          if (length <= 0) continue
          const at = r.at + from - r.start
          const place = () => {
            const when = this.#origin + at
            if (from === r.start) {
              edge.gain.setValueAtTime(0, when)
              edge.gain.linearRampToValueAtTime(1, when + FADE)
            }
            if (from + length >= r.end - 1e-6) {
              edge.gain.setValueAtTime(1, Math.max(when, when + length - FADE))
              edge.gain.linearRampToValueAtTime(0, when + length)
            }
            this.#sound(buffer, edge, when, from - timestamp, length)
          }
          if (early) early.push(place)
          else place()
          if (early && at - list[0].at > READY) await begin()
          while (run === this.#run && !early && this.#origin + at - this.audio.currentTime > AHEAD) await sleep(60)
        }
      }
      if (early) await begin()
    } finally {
      started()
    }
  }

  #sound(buffer: AudioBuffer, into: AudioNode, when: number, from: number, length: number) {
    const late = Math.max(0, this.audio.currentTime - when)
    if (late >= length) return
    const node = new AudioBufferSourceNode(this.audio, { buffer })
    node.connect(into)
    node.start(when + late, from + late, length - late)
    node.onended = () => this.#nodes.delete(node)
    this.#nodes.add(node)
  }

  #draw(sample: VideoSample) {
    sample.draw(this.#paper, 0, 0, this.canvas.width, this.canvas.height)
    this.ready = true
  }

  #mix(now = false) {
    const set = (g: GainNode, v: number) => (now ? (g.gain.value = v) : g.gain.setTargetAtTime(v, this.audio.currentTime, 0.012))
    set(this.master, this.loudness)
    this.#tracks.forEach((s, i) => set(s.gain, this.#volumes[i] ?? 1))
  }
}
