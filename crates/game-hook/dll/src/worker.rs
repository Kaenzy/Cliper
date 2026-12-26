//! Our own thread inside the game. It sleeps until there is something to do.

use crate::render::{DELIVERY, ORDER, SEEN};
use crate::shared::Device;
use crate::{detour, stopped};
use cliper_hook_link::{now, ticks_per_second, Link, Reason};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering::*;
use std::sync::PoisonError;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects, INFINITE};

/// How often to look after the recorder while it records, in milliseconds.
const ROUND: u32 = 2000;

pub fn run(link: &'static Link) {
    if catch_unwind(AssertUnwindSafe(|| work(link))).is_err() {
        crate::stop(link, Reason::Broken);
    }
}

fn work(link: &Link) {
    let Ok(drawn) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return crate::stop(link, Reason::Broken);
    };
    let mut w = Worker { link, drawn, installed: false, refused: false, device: None, session: 0, since: 0 };
    loop {
        w.look();
        let wait = if w.session == 0 { INFINITE } else { ROUND };
        let event = unsafe { WaitForMultipleObjects(&[link.wake, drawn], false, wait) };
        if event.0 == WAIT_OBJECT_0.0 + 1 {
            w.hand_over();
        }
    }
}

struct Worker<'a> {
    link: &'a Link,
    /// Signalled when the graphics chip has finished a picture.
    drawn: HANDLE,
    installed: bool,
    /// This session does not get anything.
    refused: bool,
    /// Kept until the game ends. Making another one for every recording can hold the game up for
    /// 50 ms, and the driver does not give all of the memory back.
    device: Option<Device>,
    session: u32,
    since: i64,
}

impl Worker<'_> {
    fn look(&mut self) {
        let session = self.link.session.load(Acquire);
        if session != self.session {
            (self.session, self.since) = (session, now());
            self.refused = false;
            if let Err(reason) = self.begin() {
                self.refused = true;
                self.link.report(session, reason);
            }
        }
        if session == 0 {
            return;
        }
        // Also covers a recorder that was killed or hangs.
        if now() - self.link.alive.load(Relaxed).max(self.since) > 5 * ticks_per_second() {
            let _ = self.link.session.compare_exchange(session, 0, AcqRel, Relaxed);
            self.link.wake();
        }
        if self.refused || stopped().is_some() {
            return;
        }
        // OpenGL may come later than the window. If it never comes, the test at the end tells.
        if !self.installed {
            match detour::install() {
                Ok(()) => self.installed = true,
                Err(Reason::NotOpenGl) => {}
                Err(reason) => return crate::stop(self.link, reason),
            }
        }
        if let Err(reason) = self.fill_order() {
            crate::stop(self.link, reason);
        }
        // The window is there, but its pictures come from somewhere else, such as Direct3D or Vulkan.
        if SEEN.load(Relaxed) != session && now() - self.since > 5 * ticks_per_second() {
            self.link.report(session, Reason::NotOpenGl);
        }
    }

    fn begin(&self) -> Result<(), Reason> {
        if self.session == 0 {
            return Ok(());
        }
        if let Some(reason) = stopped() {
            return Err(reason);
        }
        // The list may have changed since the last recording.
        match crate::allowed(self.link) {
            true => Ok(()),
            false => Err(Reason::NotIncluded),
        }
    }

    fn fill_order(&mut self) -> Result<(), Reason> {
        let Some(order) = ORDER.lock().unwrap_or_else(PoisonError::into_inner).take() else { return Ok(()) };
        let device = match self.device.take().filter(|d| d.fits(&order.chip)) {
            Some(d) => d,
            None => Device::new(order.chip)?,
        };
        let textures = device.textures(order.size)?;
        self.device = Some(device);
        self.expect_next();
        *DELIVERY.lock().unwrap_or_else(PoisonError::into_inner) = Some((order.session, textures));
        Ok(())
    }

    fn hand_over(&mut self) {
        let Some(d) = &self.device else { return };
        let number = unsafe { d.fence.GetCompletedValue() };
        if number == u64::MAX {
            return crate::stop(self.link, Reason::DeviceLost);
        }
        self.link.finished(self.link.generation.load(Acquire), number);
        self.expect_next();
    }

    fn expect_next(&self) {
        if let Some(d) = &self.device {
            unsafe {
                let next = d.fence.GetCompletedValue().saturating_add(1);
                let _ = d.fence.SetEventOnCompletion(next, self.drawn);
            }
        }
    }
}
