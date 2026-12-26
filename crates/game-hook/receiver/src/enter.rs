//! Brings the DLL into the game: a message hook on the window's thread, taken away again as soon as
//! the DLL has answered. This is the documented way of Windows for getting a DLL into another
//! program. Nothing is written into the game from outside, and a refusal is accepted.

use crate::caution::anti_cheat;
use crate::included::{look, owner, Included};
use cliper_hook_link::{Link, Reason, Rule, VERSION};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::thread::sleep;
use std::time::Duration;
use windows::core::{s, BOOL, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Games do not look at their messages while they load.
const PATIENCE: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(20);

/// Whether this window may be recorded, and by which rule. Only asks Windows and looks at files, and
/// does not touch the game.
pub fn check(window: HWND, game: &Included) -> Result<Rule, Reason> {
    let seen = look(window).ok_or(Reason::NotIncluded)?;
    let rule = game.rule_for(&seen).ok_or(Reason::NotIncluded)?;
    if !game.anti_cheat && anti_cheat(Path::new(&seen.path)).is_some() {
        return Err(Reason::AntiCheat);
    }
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, owner(window).0).map_err(|_| Reason::NotAllowed)?;
        let p = Handle(p);
        let mut old = BOOL(0);
        IsWow64Process(p.0, &mut old).map_err(|_| Reason::NotAllowed)?;
        match old.as_bool() {
            true => Err(Reason::ThirtyTwoBit),
            false => Ok(rule),
        }
    }
}

/// Loads the DLL into the game unless it is still there from before. Takes up to ten seconds.
pub fn enter(link: &Link, session: u32, window: HWND, dll: &Path, cancel: &AtomicBool) -> Result<(), Reason> {
    let arrived = || match link.loaded.load(Acquire) {
        // It went away again because its own look at the game gave another result.
        0 => link.trouble_of(session).map(Err),
        VERSION => Some(Ok(())),
        _ => Some(Err(Reason::OldVersion)),
    };
    if let Some(r) = arrived() {
        return r;
    }
    unsafe {
        let module = LoadLibraryW(&HSTRING::from(dll)).map_err(|_| Reason::NoFile)?;
        let _module = Module(module);
        let entry = GetProcAddress(module, s!("cliper_message")).ok_or(Reason::NoFile)?;
        let entry: HOOKPROC = Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT>(entry));
        let hook = SetWindowsHookExW(WH_GETMESSAGE, entry, Some(module.into()), owner(window).1).map_err(|_| Reason::NotAllowed)?;
        let _hook = Hook(hook, window);
        for _ in 0..PATIENCE.as_millis() / STEP.as_millis() {
            // An empty message, so that the thread looks into its queue. Games ignore it.
            PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0)).map_err(|_| Reason::NotAllowed)?;
            sleep(STEP);
            if let Some(r) = arrived() {
                return r;
            }
            if cancel.load(Relaxed) {
                break;
            }
        }
        Err(Reason::NoAnswer)
    }
}

pub struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Module(HMODULE);

impl Drop for Module {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

struct Hook(HHOOK, HWND);

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
            // Windows lets go of a DLL that did not stay when the thread sees its next message.
            let _ = PostMessageW(Some(self.1), WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}
