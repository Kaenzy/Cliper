//! Decides when to record: follows games, owns the engine, and saves clips.

use crate::games::{self, Detector, Scene};
use crate::hotkeys::Action;
use crate::journal::{Journal, Observer};
use crate::library::Library;
use crate::settings::Settings;
use crate::toast::{chime, Mood, Toaster};
use crate::{names, shell, Notify};
use cliper_engine::audio::{can_record_one_program, AudioSettings, MicChoice, Sound};
use cliper_engine::engine::{Config, Engine, Level, Target, LEVELS};
use cliper_engine::mp4::Written;
use cliper_engine::sysinfo;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long the buffer survives after a game closes, so its last moments can still be saved.
const GRACE: Duration = Duration::from_secs(60);
/// What clips are called when no game is involved.
const DESKTOP: &str = "Desktop";
/// The reason shown when the user paused recording.
pub const BY_HAND: &str = "You paused it";
const LOW_SPACE: u64 = 2 << 30;
const NO_SPACE: u64 = 500 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// First run is not finished.
    #[default]
    Off,
    /// No game is running.
    Waiting,
    Buffering,
    Paused,
    Problem,
}

/// Advice after a game in which too many frames had to be skipped.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Hint {
    pub game: String,
    pub level: String,
}

/// What the dashboard and the tray show.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Live {
    pub state: State,
    pub game: Option<String>,
    /// Why recording is paused, or what the problem is.
    pub why: String,
    pub recording_since: Option<i64>,
    pub muted: bool,
    pub low_space: bool,
    pub hint: Option<Hint>,
    /// What is being recorded, for the settings page.
    pub encoder: String,
    pub hardware: bool,
    pub size: (u32, u32, u32),
}

/// The settings that need a fresh engine when they change.
#[derive(Clone, Debug, PartialEq)]
struct Setup {
    level: Level,
    audio: AudioSettings,
    allow_software: bool,
    /// Another game starts with an empty buffer. One that is not tied to games just goes on.
    game: Option<u32>,
}

struct Running {
    engine: Engine,
    setup: Setup,
    name: String,
    recording: Option<i64>,
    /// Since when the engine reports a problem.
    trouble: Option<Instant>,
    /// When the game closed.
    ended: Option<Instant>,
    observer: Observer,
}

pub struct Recorder {
    settings: Arc<Mutex<Settings>>,
    library: Arc<Library>,
    toaster: Toaster,
    notify: Notify,
    pub journal: Journal,
    buffer_dir: PathBuf,
    default_folder: PathBuf,
    running: Mutex<Option<Running>>,
    live: Mutex<Live>,
    names: Mutex<Vec<PathBuf>>,
    /// Set while the user records the desktop by hand, without a game.
    desktop: Mutex<Option<Target>>,
    paused: AtomicBool,
    muted: AtomicBool,
    /// Set while the quality test needs the graphics chip for itself.
    testing: AtomicBool,
    new_rules: AtomicBool,
    wake: SyncSender<()>,
    /// Shared with every clip that is still being written.
    saving: Arc<()>,
}

struct Wanted {
    target: Target,
    name: String,
    pid: Option<u32>,
    pause: Option<String>,
}

/// What to record when recording is not tied to a game.
fn whole_screen(screen: Option<String>, scene: Option<Scene>) -> Wanted {
    let chosen = screen.clone().unwrap_or_else(games::main_monitor);
    let mut target = Target { monitor: screen, ..Default::default() };
    let mut name = DESKTOP.to_string();
    // "Only the game's sound" applies as long as the game runs, also behind other windows.
    let pid = scene.as_ref().map(|c| c.game.pid);
    if let Some(c) = scene.filter(|c| c.visible) {
        // A game that fills the screen is all there is to see, and recording just the game costs
        // it much less.
        if c.alone && c.target.monitor.as_ref() == Some(&chosen) {
            target = c.target;
        }
        name = c.game.name;
    }
    Wanted { target, name, pid, pause: None }
}

impl Recorder {
    pub fn start(settings: Arc<Mutex<Settings>>, library: Arc<Library>, notify: Notify, journal: Journal, buffer_dir: PathBuf, default_folder: PathBuf) -> Arc<Recorder> {
        let (wake, rx) = sync_channel(1);
        let r = Arc::new(Recorder {
            settings,
            library,
            toaster: Toaster::start(),
            notify,
            journal,
            buffer_dir,
            default_folder,
            running: Mutex::default(),
            live: Mutex::default(),
            names: Mutex::default(),
            desktop: Mutex::default(),
            paused: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            testing: AtomicBool::new(false),
            new_rules: AtomicBool::new(false),
            wake,
            saving: Arc::default(),
        });
        let me = r.clone();
        std::thread::Builder::new().name("cliper-watch".into()).spawn(move || me.watch(rx)).expect("no threads left");
        r
    }

    fn watch(&self, wake: Receiver<()>) {
        let mut detector = Detector::default();
        let mut round = 0u32;
        loop {
            if self.new_rules.swap(false, Relaxed) {
                detector.reset();
            }
            self.update(&mut detector, round % 30 == 0);
            round = round.wrapping_add(1);
            let busy = self.running.lock().unwrap().is_some();
            let _ = wake.recv_timeout(Duration::from_millis(if busy { 1000 } else { 2000 }));
        }
    }

    /// Looks at the situation again right now instead of at the next round.
    pub fn refresh(&self) {
        let _ = self.wake.try_send(());
    }

    pub fn rules_changed(&self) {
        self.new_rules.store(true, Relaxed);
        self.refresh();
    }

    pub fn live(&self) -> Live {
        self.live.lock().unwrap().clone()
    }

    /// Whether the computer should be left alone because someone is playing right now.
    pub fn is_playing(&self) -> bool {
        self.live.lock().unwrap().state == State::Buffering && !games::cliper_is_in_front()
    }

    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    fn update(&self, detector: &mut Detector, check_disk: bool) {
        let s = self.settings();
        let scene = detector.update(&s);
        let desktop = self.desktop.lock().unwrap().clone();
        let wanted = if !s.ready || self.testing.load(Relaxed) {
            None
        } else if let Some(target) = desktop {
            Some(Wanted { target, name: DESKTOP.into(), pid: None, pause: None })
        } else if s.only_games {
            scene.map(|c| {
                let pause = (!c.visible).then(|| format!("{} is in the background", c.game.name));
                Wanted { target: c.target, name: c.game.name, pid: Some(c.game.pid), pause }
            })
        } else {
            Some(whole_screen(s.screen.clone(), scene))
        };
        let wanted = wanted.map(|mut w| {
            if self.paused.load(Relaxed) {
                w.pause = Some(BY_HAND.into());
            } else if s.pause_on_battery && sysinfo::on_battery() == Some(true) {
                w.pause = Some("Running on battery".into());
            }
            w
        });

        let mut slot = self.running.lock().unwrap();
        let recording = slot.as_ref().is_some_and(|r| r.recording.is_some());
        match (wanted, &mut *slot) {
            (None, None) => {}
            (None, Some(r)) => {
                r.engine.set_paused(true);
                r.observer.interrupt();
                if r.recording.is_some() {
                    self.finish_recording(r);
                }
                let ended = *r.ended.get_or_insert_with(Instant::now);
                if ended.elapsed() > GRACE || !s.ready || self.testing.load(Relaxed) {
                    self.close(slot.take());
                }
            }
            (Some(w), old) => {
                let setup = self.setup(&s, w.pid);
                // A recording is never cut short by a changed setting.
                if old.as_ref().is_none_or(|r| r.setup != setup && !recording) {
                    self.close(old.take());
                    *old = self.open(&s, &w, setup);
                }
                if let Some(r) = old {
                    r.ended = None;
                    if r.name != w.name {
                        self.write_down(r);
                        r.name = w.name;
                    }
                    r.engine.set_target(w.target.clone());
                    r.engine.set_paused(w.pause.is_some());
                    r.engine.set_buffer_secs(s.buffer_secs);
                    r.engine.set_mic_muted(self.muted.load(Relaxed));
                    let mut why = w.pause.unwrap_or_default();
                    let status = r.engine.status();
                    let problem = status.problem.clone();
                    // During a pause there is nothing to record, so a problem says nothing.
                    r.trouble = (problem.is_some() && why.is_empty()).then(|| r.trouble.unwrap_or_else(Instant::now));
                    // Starting up and switching screens take a moment and are not worth a warning.
                    let trouble = r.trouble.is_some_and(|t| t.elapsed() > Duration::from_secs(4));
                    let state = match problem {
                        Some(p) if trouble && why.is_empty() => {
                            why = p;
                            State::Problem
                        }
                        _ if why.is_empty() => State::Buffering,
                        _ => State::Paused,
                    };
                    match state {
                        State::Buffering => r.observer.round(&r.engine, &status, &w.target, w.pid),
                        State::Problem => r.observer.trouble(&why),
                        _ => r.observer.interrupt(),
                    }
                    if check_disk {
                        self.check_disk(&s, r);
                    }
                    let (game, since) = (r.name.clone(), r.recording);
                    drop(slot);
                    if state == State::Problem && self.live().state != State::Problem {
                        self.toaster.show("Cliper can't record", why.clone(), Mood::Bad);
                    }
                    return self.show(|l| {
                        l.state = state;
                        l.game = Some(game);
                        l.why = why;
                        l.recording_since = since;
                        l.muted = self.muted.load(Relaxed);
                        l.encoder = status.encoder;
                        l.hardware = status.hardware;
                        l.size = (status.width, status.height, status.fps);
                    });
                }
            }
        }
        drop(slot);
        let paused = self.paused.load(Relaxed);
        self.show(|l| {
            l.state = match (s.ready, paused) {
                (false, _) => State::Off,
                (_, true) => State::Paused,
                _ => State::Waiting,
            };
            l.why = if paused && s.ready { BY_HAND.into() } else { String::new() };
            l.game = None;
            l.recording_since = None;
            l.muted = self.muted.load(Relaxed);
        });
    }

    fn show(&self, change: impl FnOnce(&mut Live)) {
        let mut live = self.live.lock().unwrap();
        let mut new = live.clone();
        change(&mut new);
        if new != *live {
            *live = new.clone();
            drop(live);
            (self.notify)("live", serde_json::to_value(new).unwrap_or_default());
        }
    }

    fn setup(&self, s: &Settings, pid: Option<u32>) -> Setup {
        // Without a game, as in a desktop recording, there is only the sound of the computer.
        let sound = match (s.sound_source.as_str(), pid.filter(|_| can_record_one_program())) {
            ("game", Some(pid)) => Sound::Game(pid),
            ("separate", Some(pid)) => Sound::Separate(pid),
            _ => Sound::Everything,
        };
        let mic = match &s.mic_device {
            _ if !s.mic => MicChoice::Off,
            Some(id) => MicChoice::Device(id.clone()),
            None => MicChoice::Default,
        };
        let level = LEVELS.into_iter().find(|l| l.id == s.level).unwrap_or(LEVELS[0]);
        Setup {
            level: s.bitrate.map_or(level, |mbit| level.with_mbit(mbit)),
            audio: AudioSettings { sound, mic, mic_gain: s.mic_gain },
            allow_software: s.allow_software,
            game: pid.filter(|_| s.only_games),
        }
    }

    fn open(&self, s: &Settings, w: &Wanted, setup: Setup) -> Option<Running> {
        // Less than usual when the computer is short of memory; the rest goes to disk.
        let (_, free) = sysinfo::memory();
        let ram_budget = (free / 10).clamp(24 << 20, 128 << 20) as usize;
        let cfg = Config {
            level: setup.level,
            buffer_secs: s.buffer_secs,
            ram_budget,
            spill_dir: self.buffer_dir.clone(),
            audio: setup.audio.clone(),
            allow_software: setup.allow_software,
            force_software: false,
            route: None,
            constant_load: false,
        };
        match Engine::start(cfg, w.target.clone()) {
            Ok(engine) => Some(Running { engine, setup, name: w.name.clone(), recording: None, trouble: None, ended: None, observer: Observer::default() }),
            Err(e) => {
                self.toaster.show("Cliper can't record", e.to_string(), Mood::Bad);
                None
            }
        }
    }

    /// Ends an engine and looks back at how it went.
    fn close(&self, r: Option<Running>) {
        let Some(mut r) = r else { return };
        if r.recording.is_some() {
            self.finish_recording(&mut r);
        }
        self.write_down(&mut r);
        let s = r.engine.stats();
        let total = s.fresh + s.repeated + s.skipped;
        let level = r.setup.level;
        let lighter = LEVELS.iter().rev().find(|l| (l.height * l.fps) < level.height * level.fps);
        if let Some(l) = lighter.filter(|_| total > 120 * level.fps as u64 && s.skipped * 100 > total * 3) {
            self.show(|live| live.hint = Some(Hint { game: r.name.clone(), level: l.id.into() }));
        }
    }

    /// Notes how it went in the game that is now over.
    fn write_down(&self, r: &mut Running) {
        let text = std::mem::take(&mut r.observer).finish(r.setup.level, &r.engine.status(), shell::local_time());
        if let Some(t) = text.filter(|_| r.name != DESKTOP) {
            self.journal.add(&r.name, t);
        }
    }

    pub fn dismiss_hint(&self) {
        self.show(|l| l.hint = None);
    }

    fn check_disk(&self, s: &Settings, r: &mut Running) {
        let Some(free) = sysinfo::free_disk(&s.folder) else { return };
        let low = free < LOW_SPACE;
        if low && !self.live().low_space {
            self.toaster.show("The disk is almost full", format!("{:.1} GB left for clips", free as f64 / 1e9), Mood::Bad);
        }
        self.show(|l| l.low_space = low);
        if free < NO_SPACE && r.recording.is_some() {
            self.finish_recording(r);
        }
    }

    /// The clips folder, or the usual one if a drive is missing. A clip must never be lost to that.
    fn folder(&self) -> PathBuf {
        let folder = self.settings().folder;
        if std::fs::create_dir_all(&folder).is_ok() { folder } else { self.default_folder.clone() }
    }

    fn new_path(&self, name: &str) -> PathBuf {
        let mut names = self.names.lock().unwrap();
        let stem = names::clip_name(name, shell::local_time());
        // A clip still being written has no file yet, so remember names that were handed out.
        let path = names::free_path(&self.folder(), &stem, "mp4", |p| p.exists() || names.iter().any(|n| n == p));
        names.push(path.clone());
        path
    }

    fn feedback(&self, title: &str, detail: String, mood: Mood) {
        let s = self.settings();
        if s.sound {
            chime(mood);
        }
        // Failures are always shown.
        if s.toast || mood == Mood::Bad {
            self.toaster.show(title, detail, mood);
        }
    }

    fn keep(&self, name: &str, files: &[Written], title: &str) {
        let clips: Vec<_> = files.iter().filter_map(|w| self.library.add_new(w)).collect();
        (self.notify)("library", serde_json::to_value(clips).unwrap_or_default());
        let secs = files.iter().map(|w| w.seconds).sum::<f64>().round() as u64;
        let time = if secs < 60 { format!("{secs} s") } else { format!("{}:{:02} min", secs / 60, secs % 60) };
        self.feedback(title, format!("{name}, {time}"), Mood::Good);
    }

    pub fn act(self: &Arc<Self>, action: Action) {
        match action {
            Action::Save => self.save(),
            Action::Record => self.toggle_recording(),
            Action::Mute => self.toggle_mute(),
        }
    }

    pub fn save(self: &Arc<Self>) {
        let slot = self.running.lock().unwrap();
        let Some(r) = &*slot else {
            let detail = if self.settings().only_games { "Cliper starts with your next game" } else { "Cliper is just starting" };
            return self.feedback("Nothing to save yet", detail.into(), Mood::Bad);
        };
        let (me, name, saving) = (self.clone(), r.name.clone(), self.saving.clone());
        let path = self.new_path(&name);
        r.engine.save(self.settings().buffer_secs, path, move |result| {
            match result {
                Ok(w) => me.keep(&name, &[w], "Clip saved"),
                Err(e) => me.feedback("Clip not saved", e.to_string(), Mood::Bad),
            }
            drop(saving);
        });
    }

    pub fn toggle_recording(&self) {
        let mut slot = self.running.lock().unwrap();
        if let Some(r) = slot.as_mut().filter(|r| r.recording.is_some()) {
            self.finish_recording(r);
            *self.desktop.lock().unwrap() = None;
            drop(slot);
            return self.refresh();
        }
        let s = self.settings();
        if !s.ready || self.testing.load(Relaxed) {
            return;
        }
        // Without a game, record the screen the user is looking at.
        if slot.as_ref().is_none_or(|r| r.ended.is_some()) {
            let target = Target { monitor: Some(games::front_monitor()), ..Default::default() };
            *self.desktop.lock().unwrap() = Some(target.clone());
            self.close(slot.take());
            let w = Wanted { target, name: DESKTOP.into(), pid: None, pause: None };
            *slot = self.open(&s, &w, self.setup(&s, None));
        }
        let Some(r) = slot.as_mut() else { return };
        match r.engine.start_recording(self.new_path(&r.name)) {
            Ok(()) => {
                r.recording = Some(shell::unix_ms());
                self.feedback("Recording", format!("{} stops it", s.record_key), Mood::Good);
            }
            Err(e) => {
                *self.desktop.lock().unwrap() = None;
                self.feedback("Could not start recording", e.to_string(), Mood::Bad);
            }
        }
        drop(slot);
        self.refresh();
    }

    fn finish_recording(&self, r: &mut Running) {
        r.recording = None;
        match r.engine.stop_recording() {
            Ok(files) => self.keep(&r.name, &files, "Recording saved"),
            Err(e) => self.feedback("Recording not saved", e.to_string(), Mood::Bad),
        }
    }

    pub fn toggle_mute(&self) {
        if !self.settings().mic {
            return self.feedback("The microphone is off", "Turn it on in Settings".into(), Mood::Bad);
        }
        let muted = !self.muted.fetch_xor(true, Relaxed);
        if let Some(r) = &*self.running.lock().unwrap() {
            r.engine.set_mic_muted(muted);
        }
        self.feedback(if muted { "Microphone muted" } else { "Microphone on" }, String::new(), Mood::Good);
        self.show(|l| l.muted = muted);
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Relaxed);
        self.refresh();
    }

    /// Runs `work` while nothing else records, so that measurements are not disturbed.
    pub fn alone<T>(&self, work: impl FnOnce() -> T) -> T {
        self.testing.store(true, Relaxed);
        let old = self.running.lock().unwrap().take();
        self.close(old);
        let result = work();
        self.testing.store(false, Relaxed);
        self.refresh();
        result
    }

    /// Finishes everything before Cliper quits.
    pub fn shut_down(&self) {
        self.testing.store(true, Relaxed);
        let old = self.running.lock().unwrap().take();
        self.close(old);
        // Somebody may have pressed the key just before. Long clips take some seconds to write.
        let began = Instant::now();
        while Arc::strong_count(&self.saving) > 1 && began.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn say(&self, title: &str, detail: &str, mood: Mood) {
        self.toaster.show(title, detail, mood);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::Game;

    fn scene(visible: bool, alone: bool) -> Option<Scene> {
        let target = Target { monitor: Some("A".into()), window: Some(7), ..Default::default() };
        Some(Scene { game: Game { name: "Minecraft".into(), pid: 5 }, visible, alone, target })
    }

    #[test]
    fn records_only_the_game_when_it_fills_the_chosen_screen() {
        let window = |screen: &str, scene| whole_screen(Some(screen.into()), scene).target.window;
        assert_eq!(window("A", scene(true, true)), Some(7));
        assert_eq!(window("A", scene(true, false)), None, "there is more to see than the game");
        assert_eq!(window("B", scene(true, true)), None, "the game is on another screen");
        assert_eq!(window("A", scene(false, false)), None);
        assert_eq!(window("A", None), None);
    }

    #[test]
    fn behind_other_windows_a_game_still_has_its_sound() {
        let w = whole_screen(Some("A".into()), scene(false, false));
        assert_eq!((w.name.as_str(), w.pid), (DESKTOP, Some(5)));
    }
}
