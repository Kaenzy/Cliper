//! The way into the recorder: runs picture and sound in the background, holds the replay buffer
//! and turns it into files. The picture has a file of its own, `engine/video.rs`.

mod video;

use crate::audio::{self, AudioControl, AudioSettings};
use crate::capture::size_of_rect;
use crate::clock::{self, Clock, MILLI, SECOND};
use crate::gpu::{self, Monitor};
use crate::mp4::{self, Recording, Written};
use crate::ring::{Chunk, Ring, Spiller};
use crate::route::{Route, Scene};
use crate::{ComGuard, Context, Error, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub id: &'static str,
    pub name: &'static str,
    pub height: u32,
    pub fps: u32,
    pub mean: u32,
    pub peak: u32,
}

impl Level {
    /// The same picture with another bitrate. Quick scenes may use twice the average, up to what
    /// phones and TVs still play.
    pub fn with_mbit(self, mbit: u32) -> Level {
        let mean = mbit * 1_000_000;
        Level { mean, peak: (mean * 2).min(62_000_000).max(mean), ..self }
    }
}

/// The average bitrates are those people know from Medal: 15 Mbit/s for 1080p, 10 for 720p, both at
/// 60 fps. When the player turns quickly, about twice as much looks cleaner (measured in CS:GO, GTA V
/// and Rust, see examples/quality.rs), hence the high peaks. The user can choose another average.
pub const LEVELS: [Level; 3] = [
    Level { id: "light", name: "Light", height: 720, fps: 30, mean: 6_000_000, peak: 12_000_000 },
    Level { id: "balanced", name: "Balanced", height: 720, fps: 60, mean: 10_000_000, peak: 20_000_000 },
    Level { id: "high", name: "High", height: 1080, fps: 60, mean: 15_000_000, peak: 30_000_000 },
];

#[derive(Clone, Debug)]
pub struct Config {
    pub level: Level,
    pub buffer_secs: u32,
    /// Replay data kept in RAM. Anything beyond this moves to `spill_dir`.
    pub ram_budget: usize,
    pub spill_dir: PathBuf,
    pub audio: AudioSettings,
    pub allow_software: bool,
    pub force_software: bool,
    /// Takes the picture only this way. For tests; normally the engine finds the best way itself.
    pub route: Option<Route>,
    /// Encode every tick even when the screen is still. Only used to measure the worst case.
    pub constant_load: bool,
}

/// What to record. The app updates this when the game window moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    /// Monitor id, or the primary monitor if `None`.
    pub monitor: Option<String>,
    /// Part of the monitor, for games in a window.
    pub area: Option<RECT>,
    /// The game's window. Without one, everything on the monitor is recorded.
    pub window: Option<isize>,
    /// Whether Windows says that a game has a screen to itself.
    pub exclusive: bool,
}

impl Target {
    /// The screen it is on.
    pub fn screen(&self) -> Result<Monitor> {
        let all = gpu::monitors()?;
        let wanted = self.monitor.as_ref().and_then(|id| all.iter().position(|m| m.id == *id));
        let i = wanted.or(all.iter().position(|m| m.primary)).unwrap_or(0);
        all.into_iter().nth(i).ok_or_else(|| Error::new("No screen is connected"))
    }

    fn scene(&self) -> Scene {
        Scene { window: self.window, size: self.area.map(size_of_rect), exclusive: self.exclusive }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Set while recording is impossible, with the reason in plain words.
    pub problem: Option<String>,
    pub encoder: String,
    pub hardware: bool,
    /// The way the picture is taken, and why better ones are not used.
    pub source: String,
    pub notes: Vec<String>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Default)]
struct Counters {
    fresh: AtomicU64,
    repeated: AtomicU64,
    skipped: AtomicU64,
    packets: AtomicU64,
    latency: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// New frames recorded, still frames repeated, and frames skipped because the PC was too busy.
    pub fresh: u64,
    pub repeated: u64,
    pub skipped: u64,
    /// Average time from a frame appearing to it being safely in the buffer.
    pub latency_ms: f64,
    pub filled_secs: f64,
    pub ram_bytes: usize,
    pub total_bytes: usize,
}

struct Shared {
    clock: Clock,
    ring: Mutex<Ring>,
    status: Mutex<Status>,
    target: Mutex<Target>,
    video_size: Mutex<Option<(u32, u32)>>,
    target_version: AtomicU32,
    audio: AudioControl,
    recorder: Mutex<Option<Sender<Message>>>,
    record_from: AtomicI64,
    video_done: AtomicI64,
    want_key: AtomicBool,
    stop: AtomicBool,
    counters: Counters,
    spill: SyncSender<()>,
    /// Encoders that did not work on this PC, so the next one gets a chance.
    broken: Mutex<Vec<String>>,
    #[cfg(feature = "game-hook")]
    direct: crate::direct::Direct,
}

enum Message {
    Chunk(Arc<Chunk>),
    Finish(Vec<Arc<Chunk>>),
}

pub struct Engine {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    recording: Mutex<Option<JoinHandle<Result<Vec<Written>>>>>,
}

impl Engine {
    /// Starts buffering. Problems such as a locked screen show up in `status()` and heal by
    /// themselves, so this only fails if threads cannot start.
    pub fn start(cfg: Config, target: Target) -> Result<Engine> {
        let (spill, spill_rx) = sync_channel(1);
        let shared = Arc::new(Shared {
            clock: Clock::default(),
            ring: Mutex::new(Ring::new(cfg.buffer_secs as i64 * SECOND, cfg.ram_budget)),
            status: Mutex::default(),
            target: Mutex::new(target),
            video_size: Mutex::default(),
            target_version: AtomicU32::new(0),
            audio: AudioControl::default(),
            recorder: Mutex::new(None),
            record_from: AtomicI64::new(i64::MAX),
            video_done: AtomicI64::new(0),
            want_key: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            counters: Counters::default(),
            spill,
            broken: Mutex::default(),
            #[cfg(feature = "game-hook")]
            direct: Default::default(),
        });
        let mut threads = Vec::new();
        let mut spawn = |name: &str, f: Box<dyn FnOnce() + Send>| -> Result<()> {
            threads.push(thread::Builder::new().name(name.into()).spawn(f).ctx("starting the recorder")?);
            Ok(())
        };
        let (s, c) = (shared.clone(), cfg.clone());
        spawn("cliper-video", Box::new(move || video::run(&s, &c)))?;
        let (s, c) = (shared.clone(), cfg.clone());
        spawn("cliper-audio", Box::new(move || audio_thread(&s, &c)))?;
        // This thread ends when the engine drops the other end of its channel.
        let s = Arc::downgrade(&shared);
        spawn("cliper-disk", Box::new(move || spill_thread(s, spill_rx, &cfg.spill_dir)))?;
        Ok(Engine { shared, threads, recording: Mutex::new(None) })
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn stats(&self) -> Stats {
        let c = &self.shared.counters;
        let ring = self.shared.ring.lock().unwrap();
        let (ram_bytes, total_bytes) = ring.usage();
        let packets = c.packets.load(Relaxed).max(1);
        Stats {
            fresh: c.fresh.load(Relaxed),
            repeated: c.repeated.load(Relaxed),
            skipped: c.skipped.load(Relaxed),
            latency_ms: c.latency.load(Relaxed) as f64 / packets as f64 / MILLI as f64,
            filled_secs: ring.filled() as f64 / SECOND as f64,
            ram_bytes,
            total_bytes,
        }
    }

    pub fn set_target(&self, t: Target) {
        let mut cur = self.shared.target.lock().unwrap();
        if *cur != t {
            *cur = t;
            self.shared.target_version.fetch_add(1, Relaxed);
        }
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.clock.set_paused(paused);
    }

    pub fn is_paused(&self) -> bool {
        self.shared.clock.is_paused()
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.shared.audio.mic_muted.store(muted, Relaxed);
    }

    pub fn set_buffer_secs(&self, secs: u32) {
        self.shared.ring.lock().unwrap().set_keep(secs as i64 * SECOND);
    }

    /// Saves the last `secs` seconds. Returns at once; `done` runs on another thread. Buffering
    /// carries on, so clips may overlap.
    pub fn save(&self, secs: u32, path: PathBuf, done: impl FnOnce(Result<Written>) + Send + 'static) {
        let shared = self.shared.clone();
        let end = shared.clock.now();
        let work = move || {
            // Its turns are short but have to come in time. At a low priority, a game that keeps
            // every processor busy would hold up the clip for many seconds.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
            // The last frames and sounds are still being encoded when the key is pressed.
            let deadline = clock::now() + SECOND / 2;
            while clock::now() < deadline
                && (shared.audio.done.load(Relaxed) < end || shared.video_done.load(Relaxed) < end - 50 * MILLI)
            {
                thread::sleep(Duration::from_millis(5));
            }
            let chunks = shared.ring.lock().unwrap().snapshot(end - secs as i64 * SECOND);
            done(mp4::write_clip(&path, &chunks, end).ctx("Could not save the clip"));
        };
        if thread::Builder::new().name("cliper-save".into()).spawn(work).is_err() {
            // `done` was moved into the closure and is dropped; there is nothing left to report to.
        }
    }

    pub fn start_recording(&self, path: PathBuf) -> Result<()> {
        let mut slot = self.recording.lock().unwrap();
        if slot.is_some() {
            return Err(Error::new("Already recording"));
        }
        let (tx, rx) = channel();
        let first = Recording::create(&path).ctx("Could not start recording")?;
        *slot = Some(thread::Builder::new().name("cliper-record".into()).spawn(move || record_thread(first, &path, rx))?);
        // The next picture carries the time it was drawn, which lies just before this moment.
        self.shared.record_from.store(self.shared.clock.now() - 50 * MILLI, Relaxed);
        *self.shared.recorder.lock().unwrap() = Some(tx);
        // A recording can only begin at a keyframe, so ask for one now.
        self.shared.want_key.store(true, Relaxed);
        Ok(())
    }

    /// Finishes the recording. Usually one file; more if the graphics driver restarted meanwhile.
    pub fn stop_recording(&self) -> Result<Vec<Written>> {
        let handle = self.recording.lock().unwrap().take().ok_or_else(|| Error::new("Not recording"))?;
        thread::sleep(Duration::from_millis(200)); // let the last sounds arrive
        let ring = self.shared.ring.lock().unwrap();
        let tx = self.shared.recorder.lock().unwrap().take();
        let from = self.shared.record_from.swap(i64::MAX, Relaxed);
        let rest = ring.snapshot(from).into_iter().filter(|c| c.start >= from).collect();
        drop(ring);
        if let Some(tx) = tx {
            let _ = tx.send(Message::Finish(rest));
        }
        handle.join().map_err(|_| Error::new("The recording stopped unexpectedly"))?
    }

    pub fn is_recording(&self) -> bool {
        self.recording.lock().unwrap().is_some()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if self.is_recording() {
            let _ = self.stop_recording();
        }
        self.shared.stop.store(true, Relaxed);
        let _ = self.shared.spill.try_send(());
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Files

fn record_thread(first: Recording, path: &Path, rx: Receiver<Message>) -> Result<Vec<Written>> {
    let mut files = Vec::new();
    let mut current = first;
    let mut part = 1;
    let mut add = |current: &mut Recording, c: &Chunk, files: &mut Vec<Written>| -> Result<()> {
        if !current.add(c).ctx("Could not write the recording")? {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let next = loop {
                part += 1;
                let next = path.with_file_name(format!("{stem} ({part}).mp4"));
                // A clip saved in the same second may have this name.
                if !next.exists() {
                    break next;
                }
            };
            files.push(std::mem::replace(current, Recording::create(&next)?).finish()?);
            current.add(c)?;
        }
        Ok(())
    };
    for m in rx {
        match m {
            Message::Chunk(c) => add(&mut current, &c, &mut files)?,
            Message::Finish(rest) => {
                for c in rest {
                    add(&mut current, &c, &mut files)?;
                }
                break;
            }
        }
    }
    files.push(current.finish().ctx("Could not finish the recording")?);
    Ok(files)
}

fn spill_thread(shared: std::sync::Weak<Shared>, rx: Receiver<()>, dir: &Path) {
    let mut spiller = Spiller::new(dir);
    while rx.recv().is_ok() {
        let Some(s) = shared.upgrade() else { return };
        if s.stop.load(Relaxed) {
            return;
        }
        // A full disk is not fatal: the data simply stays in RAM.
        let _ = spiller.run(&s.ring);
    }
}

// ---------------------------------------------------------------------------------------------
// Audio

fn audio_thread(shared: &Shared, cfg: &Config) {
    let Ok(_com) = ComGuard::new() else { return };
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
    while !shared.stop.load(Relaxed) {
        let r = audio::run(&cfg.audio, &shared.clock, &shared.audio, &shared.stop, |track, data, pts| {
            shared.ring.lock().unwrap().push_audio(track, data, pts);
        });
        if r.is_err() {
            thread::sleep(Duration::from_secs(1));
        }
    }
}
