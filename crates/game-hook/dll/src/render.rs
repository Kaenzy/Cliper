//! What happens in the game's drawing thread.

use crate::copy::Copier;
use crate::gl::{self, Gl};
use crate::pace::Pace;
use crate::shared::{Chip, Textures};
use crate::LINK;
use cliper_hook_link::{now, ticks_per_second, Block, Link, Reason};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use std::sync::{Mutex, TryLockError};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{WindowFromDC, HDC};
use windows::Win32::Graphics::OpenGL::HGLRC;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

/// The textures the drawing thread needs next. The worker makes them.
pub struct Order {
    pub session: u32,
    pub size: (u32, u32),
    pub chip: Chip,
}

#[derive(Default)]
struct Drawing {
    pace: Pace,
    copier: Option<Copier>,
    /// No longer needed, and given back piece by piece. At once, it would hold the game up for about
    /// ten milliseconds.
    leaving: Option<Copier>,
    /// The session `copier` works for or an order is out for.
    session: u32,
    /// The window's size, and since when it has it.
    size: ((u32, u32), i64),
    ordered: bool,
    /// The surface of the recorded window. Comparing it is quicker than asking Windows every time.
    dc: HDC,
}

// The surface is only a number here. The game's drawing thread is the only one that uses it.
unsafe impl Send for Drawing {}

static DRAWING: Mutex<Option<Drawing>> = Mutex::new(None);
/// Whether `DRAWING` holds anything that has to be given back when the recorder leaves.
static HOLDING: AtomicBool = AtomicBool::new(false);

pub static ORDER: Mutex<Option<Order>> = Mutex::new(None);
pub static DELIVERY: Mutex<Option<(u32, Textures)>> = Mutex::new(None);

/// The last session in which the game showed a picture through OpenGL.
pub static SEEN: AtomicU32 = AtomicU32::new(0);

/// Called with every picture of the game, just before it is shown. Returns whether it is one of the
/// window that is being recorded.
pub fn before_swap(dc: HDC) -> bool {
    let Some(link) = LINK.get() else { return false };
    let session = link.session.load(Acquire);
    if session == 0 && !HOLDING.load(Relaxed) {
        return false;
    }
    // Another thread can show another window at the same time. Then this picture is left out.
    let mut guard = match DRAWING.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(g)) => g.into_inner(),
        Err(TryLockError::WouldBlock) => return false,
    };
    let d = guard.get_or_insert_default();
    let t = now();
    d.tidy();
    if session == 0 || session != d.session {
        d.retire(link);
        *d = Drawing { session, pace: std::mem::take(&mut d.pace), leaving: d.leaving.take(), ..Default::default() };
        if session == 0 {
            return false;
        }
    }
    // Other windows of the game must not use up the turn of this one.
    if dc != d.dc {
        if unsafe { WindowFromDC(dc) }.0 as u64 != link.window.load(Relaxed) {
            return false;
        }
        d.dc = dc;
    }
    let asleep = t - link.alive.load(Relaxed) > ticks_per_second();
    if asleep || !d.pace.due(t, link.grid.load(Relaxed), link.interval.load(Relaxed).max(1)) {
        return true;
    }
    if let Err(reason) = unsafe { d.picture(link, dc, t) } {
        d.retire(link);
        d.tidy_at_once();
        crate::stop(link, reason);
    }
    true
}

/// Called after a swap for which `before_swap` returned true.
pub fn after_swap() {
    if let Ok(mut guard) = DRAWING.try_lock() {
        if let Some(d) = guard.as_mut() {
            d.pace.shown(now());
        }
    }
}

impl Drawing {
    unsafe fn picture(&mut self, link: &Link, dc: HDC, t: i64) -> Result<(), Reason> {
        #[cfg(feature = "testing")]
        assert!(!crate::broken("panic"));
        let window = WindowFromDC(dc);
        // The surface may have passed to another window.
        if window.0 as u64 != link.window.load(Relaxed) {
            self.dc = HDC::default();
            return Ok(());
        }
        SEEN.store(self.session, Relaxed);
        let size = size_of(window);
        let current = gl::current();
        if self.copier.as_ref().is_some_and(|c| c.textures.size != size || c.context != current.1) {
            self.retire(link);
        }
        if let Some(c) = &mut self.copier {
            return c.take(link);
        }
        if size != self.size.0 {
            // The first size of a session has not just changed.
            let first = self.size.0 == (0, 0);
            self.size = (size, if first { 0 } else { t });
            self.ordered = false;
        }
        // Minimised, or still being dragged to its new size.
        if size.0 == 0 || size.1 == 0 || t - self.size.1 < ticks_per_second() / 10 {
            return Ok(());
        }
        if !self.ordered {
            let gl = Gl::open(dc)?;
            let chip = Chip { luid: gl.luid(), name: gl.renderer() };
            if let Ok(mut o) = ORDER.try_lock() {
                *o = Some(Order { session: self.session, size, chip });
                self.ordered = true;
                link.wake();
            }
            return Ok(());
        }
        // Two connections to the same Direct3D device at a time are not allowed.
        if self.leaving.is_some() {
            return Ok(());
        }
        let Some((session, textures)) = DELIVERY.try_lock().ok().and_then(|mut d| d.take()) else { return Ok(()) };
        if session != self.session || textures.size != size {
            self.ordered = false;
            return Ok(());
        }
        let mut copier = Copier::new(Gl::open(dc)?, current, textures)?;
        copier.generation = link.replace(session, size, copier.textures.device.luid, copier.textures.handles);
        HOLDING.store(true, Relaxed);
        self.copier.insert(copier).take(link)
    }

    /// Ends the copying. From here on, `tidy` gives everything back.
    fn retire(&mut self, link: &Block) {
        self.ordered = false;
        let Some(copier) = self.copier.take() else { return };
        link.withdraw();
        // Always empty here, because `picture` waits for that before it makes a new one.
        self.leaving = Some(copier);
    }

    /// Gives back one piece, if there is any.
    fn tidy(&mut self) {
        let Some(c) = &mut self.leaving else { return };
        if unsafe { gl::current() }.1 != c.context {
            self.tidy_at_once();
        } else if unsafe { c.free_one() } {
            self.leaving = None;
            HOLDING.store(false, Relaxed);
        }
    }

    /// Gives back all that is left, with the context it belongs to made current for a moment if need be.
    fn tidy_at_once(&mut self) {
        let Some(copier) = self.leaving.take() else { return };
        HOLDING.store(false, Relaxed);
        unsafe {
            let (dc, context) = gl::current();
            if context == copier.context {
                copier.free();
            } else if gl::make_current(copier.dc, copier.context) {
                copier.free();
                gl::make_current(dc, context);
            } else {
                gl::make_current(dc, context);
                copier.abandon();
            }
        }
    }

    fn uses(&self, context: HGLRC) -> bool {
        self.copier.iter().chain(&self.leaving).any(|c| c.context == context)
    }
}

/// Called before the game deletes an OpenGL context.
pub fn before_delete(context: HGLRC) {
    let Some(link) = LINK.get() else { return };
    if !HOLDING.load(Relaxed) {
        return;
    }
    match DRAWING.try_lock() {
        Ok(mut guard) => {
            if let Some(d) = guard.as_mut().filter(|d| d.uses(context)) {
                d.retire(link);
                d.tidy_at_once();
            }
        }
        // Another window is showing a picture at this very moment, so ours cannot be tidied up.
        Err(_) => crate::stop(link, Reason::Broken),
    }
}

unsafe fn size_of(window: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    let _ = GetClientRect(window, &mut r);
    (r.right as u32, r.bottom as u32)
}

/// Average time of one call in nanoseconds, for the tests.
#[cfg(feature = "testing")]
#[no_mangle]
extern "system" fn cliper_measure(dc: HDC, calls: i64) -> f64 {
    let start = now();
    for _ in 0..calls {
        if before_swap(dc) {
            after_swap();
        }
    }
    (now() - start) as f64 * 1e9 / ticks_per_second() as f64 / calls as f64
}
