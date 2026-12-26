//! What the recorder and the DLL inside the game share: a small block of memory and the test whether a
//! window belongs to a game that was included.

mod reason;
mod rule;
mod slots;

pub use reason::Reason;
pub use rule::{file_name, is_runtime, Rule, Seen, SharedRule};
pub use slots::{Slot, SLOTS};

use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering::*};
use windows::core::{Result, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, InternalGetWindowText};

/// Has to change whenever `Block` changes.
pub const VERSION: u32 = 1;

/// Lives as long as one of the two sides has it open. Windows hands it over filled with zeros.
#[repr(C)]
pub struct Block {
    /// `VERSION` of the DLL once it works inside the game. These four bytes must never move: a newer
    /// recorder can meet an older DLL that is still in a running game.
    pub loaded: AtomicU32,

    // Written by the recorder.
    /// Counts up with every start. 0 means nobody records.
    pub session: AtomicU32,
    pub window: AtomicU64,
    /// How the person's list describes this game.
    pub rule: SharedRule,
    /// Time between two pictures, and any moment at which one is wanted. In ticks, see `now`.
    pub interval: AtomicI64,
    pub grid: AtomicI64,
    /// When the recorder last asked for a picture. The game copies nothing for a recorder that died.
    pub alive: AtomicI64,

    // Written by the game.
    /// The session in the upper half and the `Reason` it cannot work in the lower.
    pub trouble: AtomicU64,
    /// The session the textures below belong to.
    pub ready: AtomicU32,
    /// Odd while the textures are being replaced.
    pub generation: AtomicU32,
    pub width: AtomicU32,
    pub height: AtomicU32,
    pub adapter: AtomicU64,
    pub slots: [Slot; SLOTS],
    /// Pictures dropped because every texture was in use.
    pub missed: AtomicU64,
}

impl Block {
    pub fn report(&self, session: u32, reason: Reason) {
        self.trouble.store((session as u64) << 32 | reason as u64, Release);
    }

    pub fn trouble_of(&self, session: u32) -> Option<Reason> {
        let t = self.trouble.load(Acquire);
        ((t >> 32) as u32 == session).then(|| Reason::from_code(t as u32)).flatten()
    }
}

/// One side's view of the block, with the event that wakes the DLL's own thread.
pub struct Link {
    map: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    pub wake: HANDLE,
}

// The block consists of atomics only, and the handles may be used from any thread.
unsafe impl Send for Link {}
unsafe impl Sync for Link {}

impl Link {
    /// For the recorder.
    pub fn create(game: u32) -> Result<Link> {
        let size = size_of::<Block>() as u32;
        unsafe { Self::new(CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size, &name(game, "block"))?, game) }
    }

    /// For the DLL. Fails if no recorder has prepared anything, and then there is nothing to do.
    pub fn open(game: u32) -> Result<Link> {
        unsafe { Self::new(OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &name(game, "block"))?, game) }
    }

    unsafe fn new(map: HANDLE, game: u32) -> Result<Link> {
        let view = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, size_of::<Block>());
        let wake = CreateEventW(None, false, false, &name(game, "wake"));
        if view.Value.is_null() || wake.is_err() {
            let e = windows::core::Error::from_thread();
            let _ = UnmapViewOfFile(view);
            let _ = CloseHandle(map);
            return Err(e);
        }
        Ok(Link { map, view, wake: wake? })
    }

    pub fn wake(&self) {
        let _ = unsafe { SetEvent(self.wake) };
    }
}

impl std::ops::Deref for Link {
    type Target = Block;
    fn deref(&self) -> &Block {
        unsafe { &*self.view.Value.cast() }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.map);
            let _ = CloseHandle(self.wake);
        }
    }
}

/// Name of a shared object for one game. "Local" keeps it inside this user's session.
pub fn name(game: u32, what: &str) -> HSTRING {
    format!("Local\\Cliper.GameHook.{game}.{what}").into()
}

/// Windows' precise clock, the same in all programs.
pub fn now() -> i64 {
    let mut t = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut t) };
    t
}

pub fn ticks_per_second() -> i64 {
    let mut f = 0;
    let _ = unsafe { QueryPerformanceFrequency(&mut f) };
    f.max(1)
}

/// What a window looks like. The path of its program is known to the caller.
pub fn look_at(window: HWND, path: String) -> Seen {
    let (mut class, mut title) = ([0; 257], [0; 512]);
    // This way of asking for the title sends no message, so a hanging game cannot hold it up.
    let (c, t) = unsafe { (GetClassNameW(window, &mut class), InternalGetWindowText(window, &mut title)) };
    let text = |buf: &[u16], n: i32| String::from_utf16_lossy(&buf[..n.max(0) as usize]);
    Seen { path, class: text(&class, c), title: text(&title, t) }
}
