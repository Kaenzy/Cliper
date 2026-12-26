//! The part that works inside the game. It copies the finished picture into a texture shared with
//! the recorder, on the graphics chip that drew it.
//!
//! Windows loads this file into the game when the recorder places a message hook on the game's window
//! thread. The first message then runs `cliper_message`. In a program that does not fit the
//! person's own entry nothing else ever happens.
//!
//! Two threads matter from then on:
//! - the game's drawing thread, which passes through `detour` with every picture and must never wait,
//! - `worker`, a thread of our own that does everything slow and sleeps the rest of the time.

/// Whether the tests want this step to fail.
macro_rules! fails {
    ($step:literal) => {{
        #[cfg(feature = "testing")]
        let fails = crate::broken($step);
        #[cfg(not(feature = "testing"))]
        let fails = false;
        fails
    }};
}

mod copy;
mod detour;
mod gl;
mod pace;
mod render;
mod shared;
mod worker;

use cliper_hook_link::{look_at, Link, Reason, VERSION};
use std::panic::catch_unwind;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, GetWindowThreadProcessId};

/// The memory shared with the recorder. Never closed: the DLL stays until the game ends.
static LINK: OnceLock<Link> = OnceLock::new();

/// The `Reason` after an error, otherwise 0. From then on this process is left alone for good.
static STOPPED: AtomicU32 = AtomicU32::new(0);

/// Called by Windows for messages of the game's window thread while the recorder's message hook is
/// in place, which is a fraction of a second.
///
/// # Safety
/// Only for `SetWindowsHookEx` with `WH_GETMESSAGE`.
#[no_mangle]
pub unsafe extern "system" fn cliper_message(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    static ENTERED: AtomicBool = AtomicBool::new(false);
    if !ENTERED.swap(true, Relaxed) {
        let _ = catch_unwind(enter);
    }
    CallNextHookEx(None, code, w, l)
}

fn enter() {
    let me = unsafe { GetCurrentProcessId() };
    let Ok(link) = Link::open(me) else { return };
    if !allowed(&link) {
        return link.report(link.session.load(Acquire), Reason::NotIncluded);
    }
    // A copy from another folder may already be here, for example that of an older Cliper.
    if link.loaded.compare_exchange(0, VERSION, AcqRel, Relaxed).is_err() || !stay() {
        return;
    }
    if let Ok(link) = LINK.set(link).map(|_| LINK.get().unwrap()) {
        if std::thread::Builder::new().name("cliper-hook".into()).spawn(move || worker::run(link)).is_err() {
            stop(link, Reason::Broken);
        }
    }
}

/// The same test the recorder made, from the inside.
fn allowed(link: &Link) -> bool {
    let window = HWND(link.window.load(Relaxed) as _);
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
    let program = std::env::current_exe().unwrap_or_default();
    owner == unsafe { GetCurrentProcessId() } && link.rule.get().fits(&look_at(window, program.to_string_lossy().into()))
}

/// Keeps this DLL in the game until it ends. Removing code that a thread may be running crashes.
fn stay() -> bool {
    let mut module = HMODULE::default();
    let here = PCWSTR(cliper_message as *const u16);
    unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, here, &mut module).is_ok() }
}

/// Gives up in this process and tells the recorder why.
fn stop(link: &Link, reason: Reason) {
    if STOPPED.compare_exchange(0, reason as u32, AcqRel, Relaxed).is_ok() {
        link.withdraw();
        link.report(link.session.load(Acquire), reason);
    }
}

fn stopped() -> Option<Reason> {
    Reason::from_code(STOPPED.load(Acquire))
}

/// Lets the tests break one step on purpose. In a released DLL this does not exist.
#[cfg(feature = "testing")]
fn broken(step: &str) -> bool {
    std::env::var("CLIPER_HOOK_BREAK").is_ok_and(|s| s == step)
}
