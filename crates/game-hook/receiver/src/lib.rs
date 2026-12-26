//! Receives the finished pictures of a game straight from the graphics chip that draws them. Only works
//! for games the person included.
//!
//! ```no_run
//! # use cliper_game_hook::{find, Hook, Included, State};
//! # fn f(window: isize, list: &[Included], device: &windows::Win32::Graphics::Direct3D11::ID3D11Device) -> Result<(), Box<dyn std::error::Error>> {
//! let game = find(window, list)?;
//! let mut hook = Hook::start(window, 60, "cliper_game_hook.dll".into(), game);
//! // Record the normal way until this says `Ready`, and again once it says anything else.
//! if let State::Ready { adapter, .. } = hook.state() {
//!     // `device` has to be on the graphics chip with this LUID.
//!     if let Some(picture) = hook.frame(device)? {
//!         // Use picture.texture now. It is valid until the next call of `frame`.
//!     }
//! }
//! # Ok(()) }
//! ```

mod caution;
mod enter;
mod games;
mod included;
mod reading;

pub use caution::anti_cheat;
pub use cliper_hook_link::Reason;
pub use games::{from_file, running, search, Candidate};
pub use included::{find, Included};

use cliper_hook_link::{name, now, ticks_per_second, Link};
use enter::Handle;
use reading::Reading;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, OnceLock};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Still getting in, or the game shows nothing at the moment.
    Starting,
    /// Pictures of this size arrive on the graphics chip with this LUID.
    Ready { adapter: u64, size: (u32, u32) },
    /// This will not work. Record the normal way; trying again for the same game is pointless
    /// unless the reason is `NoAnswer`, `Busy` or `NotOpenGl`.
    NotPossible(Reason),
    /// The game is gone, or it gave up on us because `state` and `frame` were not called for five
    /// seconds.
    Ended,
}

pub struct Picture<'a> {
    pub texture: &'a ID3D11Texture2D,
    pub size: (u32, u32),
    /// Counts up. Skipped numbers are pictures nobody fetched in time.
    pub number: u64,
}

/// One recording of one game. Dropping it ends the recording; the game then frees everything.
pub struct Hook {
    window: HWND,
    entry: Arc<Entry>,
    reading: Option<Reading>,
}

// The window is only a number here.
unsafe impl Send for Hook {}

/// Shared with the thread that gets in, which may take a few seconds.
struct Entry {
    done: OnceLock<Result<Joined, Reason>>,
    cancel: AtomicBool,
}

struct Joined {
    link: Link,
    session: u32,
    /// Its existence tells other recorders to stay away. Windows removes it if we crash.
    _only: Handle,
}

// The handle may be closed from any thread.
unsafe impl Send for Joined {}
unsafe impl Sync for Joined {}

impl Hook {
    /// Returns at once. The rest happens on a thread, and `state` tells how it went.
    /// `game` is the entry that `find` gave for this window.
    pub fn start(window: isize, fps: u32, dll: PathBuf, game: Included) -> Hook {
        let entry = Arc::new(Entry { done: OnceLock::new(), cancel: AtomicBool::new(false) });
        let e = entry.clone();
        let work = move || {
            let result = join(HWND(window as _), fps, &dll, &game, &e.cancel);
            let _ = e.done.set(result);
        };
        if std::thread::Builder::new().name("cliper-hook-start".into()).spawn(work).is_err() {
            let _ = entry.done.set(Err(Reason::Broken));
        }
        Hook { window: HWND(window as _), entry, reading: None }
    }

    pub fn state(&self) -> State {
        let j = match self.entry.done.get() {
            None => return State::Starting,
            Some(Err(reason)) => return State::NotPossible(*reason),
            Some(Ok(j)) => j,
        };
        if !unsafe { IsWindow(Some(self.window)) }.as_bool() {
            return State::Ended;
        }
        j.link.alive.store(now(), Relaxed);
        // Read before the session: the reason is written while the session is still ours.
        let trouble = j.link.trouble_of(j.session);
        if j.link.session.load(Acquire) != j.session {
            return State::Ended;
        }
        if let Some(l) = reading::layout(&j.link, j.session) {
            return State::Ready { adapter: l.adapter, size: l.size };
        }
        trouble.map_or(State::Starting, State::NotPossible)
    }

    /// The next picture, or `None` if there is no newer one than last time. It is the newest or the
    /// one before. Call this once per recorded picture, evenly spaced: the game times its copies so
    /// that they are finished at the next call. Neither side ever waits for the other.
    ///
    /// An error means that `device` cannot open the pictures.
    pub fn frame(&mut self, device: &ID3D11Device) -> windows::core::Result<Option<Picture<'_>>> {
        let Some(Ok(j)) = self.entry.done.get() else { return Ok(None) };
        let t = now();
        let interval = j.link.interval.load(Relaxed);
        // The rest of the interval is time for the graphics chip to finish the picture.
        j.link.grid.store(t + interval / 4, Relaxed);
        j.link.alive.store(t, Relaxed);
        let Some(layout) = reading::layout(&j.link, j.session) else { return Ok(None) };
        if self.reading.as_ref().is_none_or(|r| !r.fits(&layout, device)) {
            self.reading = Reading::open(&j.link, layout, device)?;
        }
        match &mut self.reading {
            Some(r) => Ok(r.next(&j.link)),
            None => Ok(None),
        }
    }

    /// Pictures the game left out because the recorder or the graphics chip was too slow.
    pub fn missed(&self) -> u64 {
        self.entry.done.get().and_then(|j| j.as_ref().ok()).map_or(0, |j| j.link.missed.load(Relaxed))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.entry.cancel.store(true, Relaxed);
    }
}

impl Drop for Joined {
    fn drop(&mut self) {
        // A newer session belongs to someone else.
        if self.link.session.compare_exchange(self.session, 0, AcqRel, Relaxed).is_ok() {
            self.link.wake();
        }
    }
}

fn join(window: HWND, fps: u32, dll: &Path, included: &Included, cancel: &AtomicBool) -> Result<Joined, Reason> {
    let rule = enter::check(window, included)?;
    let (game, _) = included::owner(window);
    let only = unsafe {
        let m = CreateMutexW(None, false, &name(game, "recorder"));
        let taken = GetLastError() == ERROR_ALREADY_EXISTS;
        let m = Handle(m.map_err(|_| Reason::Busy)?);
        if taken {
            return Err(Reason::Busy);
        }
        m
    };
    let link = Link::create(game).map_err(|_| Reason::NotAllowed)?;
    let t = now();
    if !link.rule.set(&rule) {
        return Err(Reason::NotIncluded);
    }
    link.window.store(window.0 as u64, Relaxed);
    link.interval.store(ticks_per_second() / fps.max(1) as i64, Relaxed);
    link.grid.store(t, Relaxed);
    link.alive.store(t, Relaxed);
    // Numbers of earlier sessions must not come back, or their troubles would count for this one.
    let session = (t as u32).max(1);
    link.session.store(session, Release);
    let joined = Joined { link, session, _only: only };
    enter::enter(&joined.link, session, window, dll, cancel)?;
    joined.link.alive.store(now(), Relaxed);
    joined.link.wake();
    Ok(joined)
}
