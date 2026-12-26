//! Connects the hook to Cliper's engine. Compiled as a part of `crates/engine`, and only with the
//! feature `game-hook`. See the README of that folder.
//!
//! The normal way of recording always runs until the hook delivers, and again as soon as it stops.

use crate::capture::{Grab, Image, Source};
use crate::clock::{self, SECOND};
use crate::engine::Target;
use crate::gpu::{self, Gpu, Monitor};
use crate::mirror::picture_size;
use crate::pointer::Asked;
use crate::{Error, Result};
use cliper_game_hook::{find, Hook, State};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use windows::Win32::Foundation::{HWND, LUID, POINT, RECT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Gdi::ClientToScreen;

pub use cliper_game_hook::{from_file, running, search, Candidate, Included, Reason};

/// What the person allowed. Nothing by default.
struct Allowed {
    dll: PathBuf,
    games: Vec<Included>,
    /// Counts the changes.
    version: u32,
}

static ALLOWED: Mutex<Allowed> = Mutex::new(Allowed { dll: PathBuf::new(), games: Vec::new(), version: 0 });

/// Why games on the list are not recorded directly at the moment.
static TROUBLES: Mutex<Vec<(String, Reason)>> = Mutex::new(Vec::new());

/// The kind of chip a game turned out to need, or 0. Video encoders only start on the chip Windows
/// puts first for a program, and that is settled when the program starts.
static NEEDED: AtomicU32 = AtomicU32::new(0);

/// The kind of chip, as in `gpu::prefer`, that has to come first at the next start.
pub fn needed_chip() -> Option<u32> {
    Some(NEEDED.load(Relaxed)).filter(|c| *c != 0)
}

/// Sets the games to record directly. An empty list turns it off. Takes effect at once.
pub fn allow(dll: PathBuf, games: Vec<Included>) {
    let mut a = ALLOWED.lock().unwrap();
    if a.dll != dll || a.games != games {
        *a = Allowed { dll, games, version: a.version + 1 };
        TROUBLES.lock().unwrap().clear();
    }
}

pub fn troubles() -> Vec<(String, Reason)> {
    TROUBLES.lock().unwrap().clone()
}

/// Without a new picture for this long, something is wrong or the game loads. The normal way takes
/// over for a while then.
const SILENCE: i64 = 3 * SECOND;
const BREAK: i64 = 30 * SECOND;
/// Attempts for one game when the reason may go away by itself.
const ATTEMPTS: u32 = 3;
/// A game's title often comes later than its window, so this is asked again now and then.
const LOOK_AGAIN: i64 = 2 * SECOND;

pub enum Step {
    /// Go on as before.
    Stay,
    /// The pictures are on another graphics chip than this session, so open a new one.
    OtherChip,
    /// Take the pictures from here from now on.
    Open(Box<dyn Source>),
}

/// Lives as long as the engine.
#[derive(Default)]
pub struct Direct(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    window: Option<isize>,
    version: u32,
    name: String,
    hook: Option<Arc<Mutex<Hook>>>,
    /// Exists while the engine uses our pictures.
    in_use: Weak<()>,
    /// Set by `Pictures` when no more came.
    silent: Arc<AtomicBool>,
    /// Neither starts a hook nor uses its pictures before this time.
    not_before: i64,
    attempts: u32,
    /// The session was opened on the game's chip, and that is not the one of the screen.
    moved: bool,
    /// The chip that was asked for when the session was opened.
    placed: Option<LUID>,
}

impl Direct {
    /// The screen's chip, or the one of the game once its pictures are there.
    pub fn place(&self, monitor: &Monitor) -> Monitor {
        let mut d = self.0.lock().unwrap();
        let chip = d.ready().and_then(|luid| gpu::adapters().ok()?.into_iter().find(|a| gpu::same_luid(a.luid, luid)));
        d.placed = chip.as_ref().map(|c| c.luid);
        d.moved = chip.as_ref().is_some_and(|c| !gpu::same_luid(c.luid, monitor.adapter.luid));
        let mut place = monitor.clone();
        if let Some(chip) = chip {
            place.adapter = chip;
        }
        place
    }

    /// What to do now. Called with every tick, and costs next to nothing.
    pub fn step(&self, target: &Target, gpu: &Gpu, fps: u32) -> Step {
        let mut d = self.0.lock().unwrap();
        d.aim(target.window, fps);
        let ready = d.ready();
        let Some(hook) = d.hook.clone() else {
            // A change of the chip begins a new clip. So this happens only when the game is over or
            // the hook failed, but not while the game is minimised or loads.
            let back = d.moved && (d.not_before == i64::MAX || d.window.is_none());
            return if back { Step::OtherChip } else { Step::Stay };
        };
        if d.silent.swap(false, Relaxed) {
            d.not_before = clock::now() + BREAK;
        }
        let (Some(luid), Some(window)) = (ready, target.window) else { return Step::Stay };
        if d.in_use.strong_count() > 0 || clock::now() < d.not_before || picture_size(window).is_err() {
            return Step::Stay;
        }
        if !gpu::same_luid(luid, gpu.adapter.luid) {
            if !d.placed.is_some_and(|p| gpu::same_luid(p, luid)) {
                return Step::OtherChip;
            }
            // The session was opened for the game's chip, but had to go to another one to encode.
            d.cannot_encode(luid);
            return Step::Stay;
        }
        let in_use = Arc::new(());
        d.in_use = Arc::downgrade(&in_use);
        TROUBLES.lock().unwrap().retain(|(n, _)| *n != d.name);
        Step::Open(Box::new(Pictures {
            hook,
            window,
            size: None,
            device: gpu.device.clone(),
            pointer: Asked::new(&gpu.device),
            last: clock::now(),
            texture: None,
            silent: d.silent.clone(),
            _in_use: in_use,
        }))
    }

    /// Lets go of the game during a pause. It frees everything within a moment.
    pub fn rest(&self) {
        self.0.lock().unwrap().hook = None;
    }
}

impl Inner {
    /// Gets in when an included game appears, and out when it is gone or no longer included.
    fn aim(&mut self, window: Option<isize>, fps: u32) {
        let allowed = ALLOWED.lock().unwrap();
        if window != self.window || allowed.version != self.version {
            *self = Inner { window, version: allowed.version, moved: self.moved, ..Default::default() };
        }
        let Some(window) = window.filter(|_| !allowed.games.is_empty()) else { return };
        let now = clock::now();
        if self.hook.is_some() || now < self.not_before {
            return;
        }
        match find(window, &allowed.games) {
            Ok(game) => {
                self.name = game.name.clone();
                self.attempts += 1;
                self.hook = Some(Arc::new(Mutex::new(Hook::start(window, fps, allowed.dll.clone(), game))));
            }
            Err(_) => self.not_before = now + LOOK_AGAIN,
        }
    }

    fn ready(&mut self) -> Option<LUID> {
        let state = self.hook.as_ref()?.lock().unwrap().state();
        match state {
            State::Ready { adapter, .. } => {
                self.attempts = 0;
                return Some(LUID { LowPart: adapter as u32, HighPart: (adapter >> 32) as i32 });
            }
            State::Starting => {}
            State::Ended => self.give_up(clock::now() + SECOND),
            State::NotPossible(reason) => {
                let mut troubles = TROUBLES.lock().unwrap();
                troubles.retain(|(n, _)| *n != self.name);
                troubles.push((self.name.clone(), reason));
                let may_pass = matches!(reason, Reason::NoAnswer | Reason::Busy | Reason::NotOpenGl);
                self.give_up(if may_pass && self.attempts < ATTEMPTS { clock::now() + BREAK } else { i64::MAX });
            }
        }
        None
    }

    /// The game's pictures are of no use, at least until the next start.
    fn cannot_encode(&mut self, luid: LUID) {
        let first = gpu::adapters().ok().and_then(|a| a.first().map(|a| gpu::same_luid(a.luid, luid)));
        let reason = match gpu::kind_of(luid).filter(|_| first == Some(false)) {
            Some(kind) => {
                NEEDED.store(kind, Relaxed);
                Reason::OtherChip
            }
            None => Reason::NoEncoder,
        };
        let mut troubles = TROUBLES.lock().unwrap();
        troubles.retain(|(n, _)| *n != self.name);
        troubles.push((self.name.clone(), reason));
        drop(troubles);
        self.give_up(i64::MAX);
    }

    fn give_up(&mut self, until: i64) {
        (self.hook, self.not_before) = (None, until);
    }
}

struct Pictures {
    hook: Arc<Mutex<Hook>>,
    window: isize,
    size: Option<(u32, u32)>,
    device: ID3D11Device,
    pointer: Asked,
    last: i64,
    /// The newest picture. Holding it here lets go of the lock on the hook.
    texture: Option<ID3D11Texture2D>,
    silent: Arc<AtomicBool>,
    _in_use: Arc<()>,
}

impl Source for Pictures {
    fn grab(&mut self) -> Result<Grab<'_>> {
        let now = clock::now();
        let mut hook = self.hook.lock().unwrap();
        if !matches!(hook.state(), State::Ready { .. }) {
            return Err(Error::new("The game stopped sending pictures"));
        }
        let Some(picture) = hook.frame(&self.device)? else {
            if now - self.last < SILENCE {
                return Ok(Grab::Same);
            }
            self.silent.store(true, Relaxed);
            return Err(Error::new("The game sends no new pictures"));
        };
        self.last = now;
        if *self.size.get_or_insert(picture.size) != picture.size {
            return Err(Error::new("The game's size changed"));
        }
        let (w, h) = (picture.size.0 as i32, picture.size.1 as i32);
        let area = RECT { left: 0, top: 0, right: w, bottom: h };
        let mut at = POINT::default();
        let _ = unsafe { ClientToScreen(HWND(self.window as _), &mut at) };
        let from = RECT { left: at.x, top: at.y, right: at.x + w, bottom: at.y + h };
        let pointer = self.pointer.over(from, area);
        self.texture = Some(picture.texture.clone());
        Ok(Grab::New(Image { texture: self.texture.as_ref().unwrap(), area, pointer, moved: true }))
    }
}
