//! One clock for everything. Times are 100 ns units from the performance counter, minus any time
//! spent paused or asleep, so audio and video stay on the same timeline and leave no gap in a clip.

use crate::Result;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::*;

pub const SECOND: i64 = 10_000_000;
pub const MILLI: i64 = 10_000;

fn frequency() -> i64 {
    static F: OnceLock<i64> = OnceLock::new();
    *F.get_or_init(|| {
        let mut f = 0;
        unsafe { QueryPerformanceFrequency(&mut f).unwrap() };
        f
    })
}

/// Raw performance counter time in 100 ns units.
pub fn now() -> i64 {
    let mut t = 0;
    unsafe { QueryPerformanceCounter(&mut t).unwrap() };
    let f = frequency();
    (t / f) * SECOND + (t % f) * SECOND / f
}

/// A precise timer that lets the CPU sleep between frames.
pub struct Ticker(HANDLE);

impl Ticker {
    pub fn new() -> Result<Ticker> {
        const ALL_ACCESS: u32 = 0x1F0003;
        unsafe {
            let h = CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, ALL_ACCESS)
                .or_else(|_| CreateWaitableTimerExW(None, None, 0, ALL_ACCESS))?;
            Ok(Ticker(h))
        }
    }

    fn set(&self, t: i64) -> bool {
        let left = t - now();
        left > 0 && unsafe { SetWaitableTimer(self.0, &-left, 0, None, None, false) }.is_ok()
    }

    pub fn wait_until(&self, t: i64) {
        if self.set(t) {
            unsafe { WaitForSingleObject(self.0, 1000) };
        }
    }

    /// Waits for an event, but not longer than until `t`. False if it did not happen in time.
    pub fn wait_for(&self, event: HANDLE, t: i64) -> bool {
        self.set(t) && unsafe { WaitForMultipleObjects(&[event, self.0], false, 1000) } == WAIT_OBJECT_0
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// If nothing ran for this long, the computer was asleep.
const ASLEEP: i64 = 3 * SECOND;

#[derive(Default)]
pub struct Clock {
    paused_total: AtomicI64,
    paused_since: AtomicI64,
    /// When one of the recording threads was at work last.
    beat: Mutex<i64>,
}

impl Clock {
    /// Converts a raw time to the pausable timeline.
    pub fn map(&self, raw: i64) -> i64 {
        raw - self.paused_total.load(SeqCst)
    }

    pub fn now(&self) -> i64 {
        match self.paused_since.load(SeqCst) {
            0 => self.map(now()),
            since => self.map(since),
        }
    }

    /// Picture and sound call this in every round. The performance counter goes on while the lid of
    /// a laptop is closed; without this, the next clip would show the same picture for hours.
    pub fn beat(&self) {
        self.beat_at(now());
    }

    fn beat_at(&self, now: i64) {
        let mut last = self.beat.lock().unwrap();
        let gap = now - *last;
        if *last != 0 && gap > ASLEEP && !self.is_paused() {
            self.paused_total.fetch_add(gap, SeqCst);
        }
        *last = now.max(*last);
    }

    pub fn is_paused(&self) -> bool {
        self.paused_since.load(SeqCst) != 0
    }

    pub fn set_paused(&self, paused: bool) {
        self.beat();
        let since = self.paused_since.load(SeqCst);
        if paused && since == 0 {
            self.paused_since.store(now(), SeqCst);
        } else if !paused && since != 0 {
            self.paused_total.fetch_add(now() - since, SeqCst);
            self.paused_since.store(0, SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn pausing_removes_the_paused_time() {
        let c = Clock::default();
        let a = c.now();
        c.set_paused(true);
        let frozen = c.now();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(c.now(), frozen, "time stands still while paused");
        c.set_paused(false);
        let b = c.now();
        assert!(b - a < 30 * MILLI, "the 60 ms pause must not appear on the timeline");
    }

    #[test]
    fn a_closed_lid_leaves_no_gap() {
        let (c, t) = (Clock::default(), now());
        c.beat_at(t);
        c.beat_at(t + 2 * SECOND);
        assert_eq!(c.map(t + 2 * SECOND), t + 2 * SECOND, "that was only a busy moment");
        let morning = t + 30_000 * SECOND;
        c.beat_at(morning);
        assert_eq!(c.map(morning), t + 2 * SECOND);
        c.beat_at(morning); // the other thread
        c.beat_at(morning + SECOND);
        assert_eq!(c.map(morning + SECOND), t + 3 * SECOND);
        // Asleep during a pause: the pause already takes care of it.
        c.paused_since.store(morning + SECOND, SeqCst);
        c.beat_at(morning + 9000 * SECOND);
        assert_eq!(c.now(), t + 3 * SECOND);
    }
}
