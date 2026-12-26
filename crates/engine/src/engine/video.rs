//! The picture: finds an encoder, takes the pictures at a steady pace, changes the way of taking
//! them when `route.rs` says so, and puts the finished video into the replay buffer.

use super::{Config, Message, Shared, Target};
use crate::audio::{self, AudioSettings};
use crate::capture::{self, Grab, Source, Witness};
use crate::clock::{self, Ticker, MILLI, SECOND};
use crate::convert::{output_size, Converter};
use crate::encoder::{Frame, Packet, Settings, VideoEncoder};
use crate::gpu::{self, Gpu, Monitor};
use crate::mirror::{picture_size, place_of};
use crate::ring::StreamConfig;
use crate::route::{Chooser, Route};
use crate::{sysinfo, ComGuard, Context, Error, Result};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows::core::Interface;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Graphics::Direct3D11::ID3D11Resource;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// The thread that takes the pictures. Whatever goes wrong, it starts again until the engine stops.
pub fn run(shared: &Shared, cfg: &Config) {
    let com = match ComGuard::new() {
        Ok(c) => c,
        Err(e) => {
            shared.status.lock().unwrap().problem = Some(e.to_string());
            return;
        }
    };
    sysinfo::use_real_pixels_here();
    unsafe {
        // The work per frame is tiny. Being on time for it matters more than how long it takes.
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
    let mut chooser = Chooser::default();
    let mut wait = 250;
    let mut failures = 0;
    while !shared.stop.load(Relaxed) {
        let started = clock::now();
        let mut session = match Session::open(shared, cfg, &mut chooser) {
            Ok(s) => s,
            Err(e) => {
                pause_after(shared, e, &mut wait);
                // Everything may have been ruled out by mistake, so start over with all encoders.
                shared.broken.lock().unwrap().clear();
                continue;
            }
        };
        let Err(e) = session.run() else { continue };
        if clock::now() - started > 10 * SECOND && session.delivered {
            (wait, failures) = (250, 0);
        } else {
            failures += 1;
            if failures >= 2 || !session.delivered {
                failures = 0;
                shared.broken.lock().unwrap().push(session.encoder.name.clone());
            }
        }
        drop(session);
        pause_after(shared, e, &mut wait);
    }
    drop(com);
}

/// Shows the problem and waits before the next attempt: briefly at first, longer if it persists.
fn pause_after(shared: &Shared, e: Error, wait: &mut i64) {
    shared.status.lock().unwrap().problem = Some(e.to_string());
    let until = clock::now() + *wait * MILLI;
    *wait = (*wait * 2).min(4000);
    while clock::now() < until && !shared.stop.load(Relaxed) {
        thread::sleep(Duration::from_millis(50));
    }
}

/// How long a still image may go without a frame, so players do not think the video ended.
const STILL_GAP: i64 = 100 * MILLI;

/// How old the newest picture is on average when it is taken, measured with a game that numbers its
/// frames. It hardly depends on the screen or the frame rate.
const AGE: i64 = 8 * MILLI;

/// The size of the video. One file cannot mix sizes, so a new one would make everything in the replay
/// buffer useless. That is why it depends on the screen and not on the game's window: the game is
/// fitted in, whatever happens to its window. Only a screen of another shape is worth a new size.
fn lasting_size(kept: &mut Option<(u32, u32)>, fitting: (u32, u32)) -> (u32, u32) {
    let shape = |s: (u32, u32)| s.0 as f64 / s.1 as f64;
    let old = kept.filter(|old| (shape(*old) / shape(fitting) - 1.0).abs() < 0.02);
    *kept.insert(old.unwrap_or(fitting))
}

/// One run of the pipeline on one graphics adapter.
struct Session<'a> {
    shared: &'a Shared,
    cfg: &'a Config,
    version: u32,
    target: Target,
    monitor: Monitor,
    gpu: Gpu,
    chooser: &'a mut Chooser,
    source: Option<Box<dyn Source>>,
    /// A second route that looks at the game while the one in use is in doubt.
    witness: Option<Witness>,
    /// When the mode of the screen was last looked at.
    mode_checked: i64,
    convert: Converter,
    encoder: VideoEncoder,
    stream: Option<Arc<StreamConfig>>,
    last: Option<Frame>,
    last_pts: i64,
    last_key: i64,
    ticker: Ticker,
    /// When the encoder last took a frame while owing us packets.
    waiting_since: Option<i64>,
    delivered: bool,
}

impl<'a> Session<'a> {
    fn open(shared: &'a Shared, cfg: &'a Config, chooser: &'a mut Chooser) -> Result<Session<'a>> {
        let version = shared.target_version.load(Relaxed);
        let target = shared.target.lock().unwrap().clone();
        let monitor = target.screen()?;
        let l = cfg.level;
        let (width, height) = lasting_size(&mut shared.video_size.lock().unwrap(), output_size(monitor.size(), l.height));
        // Smaller screens need fewer bits for the same quality.
        let part = (width * height) as f64 / (l.height * l.height * 16 / 9) as f64;
        let scale = |b: u32| (b as f64 * part.clamp(0.4, 2.5)) as u32;
        let settings = Settings { width, height, fps: l.fps, mean: scale(l.mean), peak: scale(l.peak) };

        let broken = shared.broken.lock().unwrap().clone();
        #[cfg(feature = "game-hook")]
        let (gpu, encoder) = open_encoder(&shared.direct.place(&monitor), settings, cfg, &broken)?;
        #[cfg(not(feature = "game-hook"))]
        let (gpu, encoder) = open_encoder(&monitor, settings, cfg, &broken)?;
        let convert = Converter::new(&gpu, (width, height), l.fps)?;
        chooser.closed();
        chooser.allow(match cfg.route {
            Some(r) => vec![r],
            None => {
                // Duplication needs the chip the screen is wired to, and cannot turn pictures.
                let duplication = gpu::same_luid(gpu.adapter.luid, monitor.adapter.luid) && !monitor.rotated;
                Route::ALL.into_iter().filter(|r| duplication || *r != Route::Duplication).collect()
            }
        });
        chooser.aim(target.scene(), shared.clock.now());
        {
            let mut status = shared.status.lock().unwrap();
            (status.encoder, status.hardware) = (encoder.name.clone(), encoder.hardware);
            (status.width, status.height, status.fps) = (width, height, l.fps);
        }
        Ok(Session {
            shared,
            cfg,
            version,
            target,
            monitor,
            gpu,
            chooser,
            source: None,
            witness: None,
            mode_checked: 0,
            convert,
            encoder,
            stream: None,
            last: None,
            last_pts: i64::MIN,
            last_key: i64::MIN / 2,
            ticker: Ticker::new()?,
            waiting_since: None,
            delivered: false,
        })
    }

    /// Records until the engine stops or the game is on another screen.
    fn run(&mut self) -> Result<()> {
        let fps = self.cfg.level.fps as i64;
        let (mut start, mut n) = (clock::now(), 0i64);
        while !self.shared.stop.load(Relaxed) {
            self.shared.clock.beat();
            if self.shared.clock.is_paused() {
                // Closing the capture makes a pause cost nothing. The encoder stays ready.
                self.collect()?;
                self.close();
                self.chooser.closed();
                #[cfg(feature = "game-hook")]
                self.shared.direct.rest();
                (start, n) = (clock::now(), 0);
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            n += 1;
            let mut tick = start + n * SECOND / fps;
            let late = clock::now() - tick;
            if late > SECOND / fps {
                // Fell behind, for example after sleep. Continue from now instead of catching up.
                let missed = late * fps / SECOND;
                n += missed;
                tick = start + n * SECOND / fps;
                if missed < fps {
                    self.shared.counters.skipped.fetch_add(missed as u64, Relaxed);
                }
            }
            self.ticker.wait_until(tick - self.source.as_ref().map_or(0, |s| s.lead()));
            self.collect()?;
            let version = self.shared.target_version.load(Relaxed);
            if self.version != version {
                self.version = version;
                self.target = self.shared.target.lock().unwrap().clone();
                if self.target.screen()?.id != self.monitor.id {
                    return Ok(());
                }
                if self.chooser.aim(self.target.scene(), self.shared.clock.now()) {
                    self.close();
                } else if let Some(source) = &mut self.source {
                    source.follow(self.target.area);
                }
            }
            #[cfg(feature = "game-hook")]
            match self.shared.direct.step(&self.target, &self.gpu, self.cfg.level.fps) {
                crate::direct::Step::Stay => {}
                crate::direct::Step::OtherChip => return Ok(()),
                crate::direct::Step::Open(source) => {
                    self.close();
                    self.chooser.closed();
                    self.source = Some(source);
                    self.shared.want_key.store(true, Relaxed);
                    self.report(None, None);
                    self.shared.status.lock().unwrap().source = "directly from the game".into();
                }
            }
            if self.choose_source()? {
                // That took a moment, but not because the computer is too slow.
                (start, n) = (clock::now(), 0);
                continue;
            }
            let pts = self.shared.clock.map(tick - AGE);
            if pts > self.last_pts {
                self.frame(pts)?;
                self.ask();
            }
        }
        Ok(())
    }

    fn close(&mut self) {
        self.witness = None;
        if self.source.take().is_some() {
            self.convert.forget();
        }
    }

    /// Opens, changes or closes the source, as the situation demands. None of this touches the
    /// encoder, so the replay buffer carries on. Returns whether a source was opened.
    fn choose_source(&mut self) -> Result<bool> {
        // A minimised game has no picture, and what lies behind it is not for the clip.
        if let Some(Err(e)) = self.target.window.map(picture_size) {
            self.close();
            self.chooser.closed();
            self.report(None, Some(e.to_string()));
            return Ok(false);
        }
        let now = self.shared.clock.now();
        if self.chooser.check(self.is_steady(), now) {
            self.close();
        }
        // The sources are tuned to the refresh rate of the screen, and only some of them notice
        // that its mode changed.
        if self.source.is_some() && now - self.mode_checked >= SECOND {
            self.mode_checked = now;
            if self.monitor.changed() {
                self.close();
                self.chooser.closed();
            }
        }
        if self.source.is_some() {
            return Ok(false);
        }
        let Some(route) = self.chooser.next(now) else { return Ok(false) };
        let size = (self.encoder.settings.width, self.encoder.settings.height);
        // The screen may have a new mode, so it is looked up again.
        let opened = Target { monitor: Some(self.monitor.id.clone()), ..Default::default() }
            .screen()
            .and_then(|m| Ok((capture::open(route, &self.gpu, &m, &self.target, size, self.cfg.level.fps)?, m)));
        match opened {
            Ok((source, monitor)) => {
                (self.source, self.monitor) = (Some(source), monitor);
                self.chooser.opened(route, now);
                self.report(Some(route), None);
            }
            Err(e) => {
                unsafe { self.gpu.device.GetDeviceRemovedReason().ctx("The graphics driver restarted")? };
                self.chooser.failed(route, &e, only_for_now(route, &e), now);
                if self.chooser.next(now).is_none() {
                    self.report(None, Some(e.to_string()));
                }
            }
        }
        Ok(self.source.is_some())
    }

    /// Whether the game is in front, and still where the app saw it last. Otherwise a look at the
    /// screen would show something else, for example while the window is dragged.
    fn is_steady(&self) -> bool {
        self.target.window.is_some_and(|w| {
            let in_front = unsafe { GetForegroundWindow() }.0 as isize == w;
            in_front && place_of(w).is_some_and(|p| capture::crop(p, self.monitor.rect) == self.target.area)
        })
    }

    /// Lets a second route look at the game while the one in use is in doubt. That one goes on
    /// recording, so the clip never notices.
    fn ask(&mut self) {
        let now = self.shared.clock.now();
        let Some(route) = self.chooser.judge() else {
            self.witness = None;
            return;
        };
        let opening = self.witness.is_none();
        let (gpu, chooser) = (&self.gpu, &mut *self.chooser);
        let mut look = || -> Result<()> {
            let Some(w) = &mut self.witness else {
                self.witness = Some(Witness::open(route, gpu, &self.monitor, self.target.area, self.cfg.level.fps)?);
                return Ok(());
            };
            if let Some(moved) = w.look()? {
                chooser.saw(moved, now);
            }
            if chooser.look_closer(now) {
                let ours = self.source.as_ref().and_then(|s| s.current());
                chooser.looked(ours.map_or(Ok(false), |(picture, area)| w.sees_more(gpu, picture, area))?);
            }
            Ok(())
        };
        if let Err(e) = look() {
            self.witness = None;
            // Losing the screen again is normal when its mode changes.
            self.chooser.no_judge(!opening || only_for_now(route, &e), now);
        }
    }

    fn report(&self, route: Option<Route>, problem: Option<String>) {
        let mut status = self.shared.status.lock().unwrap();
        if let Some(r) = route {
            status.source = r.name().into();
        }
        (status.problem, status.notes) = (problem, self.chooser.notes(self.shared.clock.now()));
    }

    fn frame(&mut self, pts: i64) -> Result<()> {
        // Reserve the encoder first. An image taken while it is busy would be lost; left alone,
        // Windows keeps it for the next tick.
        let Some(f) = self.free_frame()? else {
            self.shared.counters.skipped.fetch_add(1, Relaxed);
            return Ok(());
        };
        if let Some(source) = &mut self.source {
            let lost = match source.grab() {
                Ok(Grab::New(image)) => {
                    self.convert.run(&image, &f.texture, f.slice)?;
                    let moved = image.moved;
                    source.done();
                    if self.chooser.picture(moved, pts) {
                        self.shared.want_key.store(true, Relaxed);
                    }
                    self.shared.counters.fresh.fetch_add(1, Relaxed);
                    return self.submit(f, pts);
                }
                Ok(Grab::Same) => None,
                // Normal when a game enters fullscreen or the resolution changes.
                Err(e) => Some(e),
            };
            if let Some(e) = lost {
                self.close();
                self.chooser.lost(&e, self.shared.clock.now());
            }
        }
        // A still screen is kept alive with copies of the last frame, which cost almost nothing.
        let due = self.cfg.constant_load || pts - self.last_pts >= STILL_GAP;
        let Some(last) = self.last.as_ref().filter(|_| due) else { return Ok(()) };
        unsafe {
            let (dst, src): (ID3D11Resource, ID3D11Resource) = (f.texture.cast()?, last.texture.cast()?);
            self.gpu.ctx.CopySubresourceRegion(&dst, f.slice, 0, 0, 0, &src, last.slice, None);
        }
        self.shared.counters.repeated.fetch_add(1, Relaxed);
        self.submit(f, pts)
    }

    /// A slot in the encoder. Gives a busy one a few milliseconds, which only this thread waits.
    fn free_frame(&mut self) -> Result<Option<Frame>> {
        for _ in 0..4 {
            if let Some(f) = self.encoder.frame()? {
                return Ok(Some(f));
            }
            thread::sleep(Duration::from_millis(1));
            self.collect()?;
        }
        self.encoder.frame()
    }

    fn submit(&mut self, f: Frame, pts: i64) -> Result<()> {
        let half = SECOND / self.cfg.level.fps as i64 / 2;
        let key = pts - self.last_key >= SECOND - half || self.shared.want_key.swap(false, Relaxed);
        if key {
            self.last_key = pts;
        }
        self.last_pts = pts;
        self.waiting_since.get_or_insert(clock::now());
        let mut sink = Sink { shared: self.shared, chooser: self.chooser, stream: &mut self.stream, settings: self.encoder.settings, audio: &self.cfg.audio, got: false };
        self.encoder.submit(&f, pts, key, |sps, pps, p| sink.store(sps, pps, p))?;
        let got = sink.got;
        self.note(got)?;
        self.last = Some(f);
        Ok(())
    }

    fn collect(&mut self) -> Result<()> {
        let mut sink = Sink { shared: self.shared, chooser: self.chooser, stream: &mut self.stream, settings: self.encoder.settings, audio: &self.cfg.audio, got: false };
        self.encoder.poll(|sps, pps, p| sink.store(sps, pps, p))?;
        let got = sink.got;
        self.note(got)
    }

    /// Notices an encoder that swallows frames without ever returning any.
    fn note(&mut self, got: bool) -> Result<()> {
        if got {
            (self.delivered, self.waiting_since) = (true, None);
        } else if self.waiting_since.is_some_and(|t| clock::now() - t > 3 * SECOND) {
            return Err(Error::new(format!("{} does not respond", self.encoder.name)));
        }
        Ok(())
    }
}

struct Sink<'a> {
    shared: &'a Shared,
    chooser: &'a mut Chooser,
    stream: &'a mut Option<Arc<StreamConfig>>,
    settings: Settings,
    audio: &'a AudioSettings,
    got: bool,
}

impl Sink<'_> {
    /// Puts a finished packet into the replay buffer and passes completed chunks on.
    fn store(&mut self, sps: &[u8], pps: &[u8], p: Packet) {
        self.got = true;
        let (shared, s) = (self.shared, self.settings);
        if p.key {
            self.chooser.keyframe(p.pts, p.data.len(), (s.width, s.height));
        }
        if p.key && self.stream.as_ref().is_none_or(|c| c.sps != sps || c.pps != pps) {
            *self.stream = Some(Arc::new(StreamConfig {
                width: s.width,
                height: s.height,
                fps: s.fps,
                sps: sps.to_vec(),
                pps: pps.to_vec(),
                audio: audio::track_names(self.audio),
            }));
        }
        let Some(config) = &self.stream else { return };
        let mut ring = shared.ring.lock().unwrap();
        if let Some(chunk) = ring.push_video(config, p.data, p.pts, p.key) {
            // Sent while the ring is locked, so stopping a recording can never miss or repeat one.
            if chunk.start >= shared.record_from.load(Relaxed) {
                if let Some(tx) = &*shared.recorder.lock().unwrap() {
                    shared.record_from.store(chunk.end + 1, Relaxed);
                    let _ = tx.send(Message::Chunk(chunk));
                }
            }
            let _ = shared.spill.try_send(());
        }
        drop(ring);
        shared.video_done.store(p.pts, Relaxed);
        shared.counters.packets.fetch_add(1, Relaxed);
        shared.counters.latency.fetch_add((shared.clock.now() - p.pts).max(0) as u64, Relaxed);
    }
}

/// During a locked screen or an admin prompt duplication is not allowed, and only waiting helps.
fn only_for_now(route: Route, e: &Error) -> bool {
    route == Route::Duplication && e.code == E_ACCESSDENIED.0
}

fn other_chip(monitor: &Monitor, s: Settings, broken: &[String]) -> Result<Option<(Gpu, VideoEncoder)>> {
    for a in gpu::adapters()?.iter().filter(|a| !gpu::same_luid(a.luid, monitor.adapter.luid)) {
        if let Ok(g) = Gpu::new(a) {
            if let Ok(e) = VideoEncoder::open(&g, s, false, broken) {
                return Ok(Some((g, e)));
            }
        }
    }
    Ok(None)
}

/// Prefers the encoder on the chip that drives the screen, because frames then never leave it.
fn open_encoder(monitor: &Monitor, s: Settings, cfg: &Config, broken: &[String]) -> Result<(Gpu, VideoEncoder)> {
    let own = Gpu::new(&monitor.adapter)?;
    if cfg.force_software {
        let e = VideoEncoder::open(&own, s, true, &[])?;
        return Ok((own, e));
    }
    let first = match VideoEncoder::open(&own, s, false, broken) {
        Ok(e) => return Ok((own, e)),
        Err(e) => e,
    };
    // Laptops with two chips: the other one can encode what Windows Graphics Capture hands it.
    if let Some(found) = other_chip(monitor, s, broken)? {
        return Ok(found);
    }
    if cfg.allow_software {
        let e = VideoEncoder::open(&own, s, true, &[])?;
        return Ok((own, e));
    }
    Err(Error::new(format!("This PC has no working hardware video encoder ({first}). Turn on software recording in Settings to record anyway")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_video_keeps_its_size() {
        let mut kept = None;
        assert_eq!(lasting_size(&mut kept, (1920, 1080)), (1920, 1080));
        assert_eq!(lasting_size(&mut kept, (1360, 768)), (1920, 1080), "a smaller screen of the same shape");
        assert_eq!(lasting_size(&mut kept, (2580, 1080)), (2580, 1080), "an ultrawide one");
        assert_eq!(lasting_size(&mut kept, (2580, 1080)), (2580, 1080));
    }
}
