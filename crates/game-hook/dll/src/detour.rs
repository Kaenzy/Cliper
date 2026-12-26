//! Puts our two functions in front of OpenGL's own. They stay until the game ends and only pass the
//! call on while nobody records.

use crate::{render, stopped, LINK};
use cliper_hook_link::Reason;
use minhook::MinHook;
use std::ffi::c_void;
use std::mem::transmute;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicPtr, Ordering::*};
use windows::core::{s, w, BOOL};
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::Graphics::OpenGL::HGLRC;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

type Swap = unsafe extern "system" fn(HDC) -> BOOL;
type Delete = unsafe extern "system" fn(HGLRC) -> BOOL;

static SWAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static DELETE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// Every way to show a picture ends in `wglSwapBuffers`, also `SwapBuffers` of gdi32.
pub fn install() -> Result<(), Reason> {
    unsafe {
        let gl = GetModuleHandleW(w!("opengl32.dll")).map_err(|_| Reason::NotOpenGl)?;
        let swap = GetProcAddress(gl, s!("wglSwapBuffers")).ok_or(Reason::NotOpenGl)? as *mut c_void;
        let delete = GetProcAddress(gl, s!("wglDeleteContext")).ok_or(Reason::NotOpenGl)? as *mut c_void;
        let place = || {
            SWAP.store(MinHook::create_hook(swap, on_swap as *mut c_void)?, Release);
            DELETE.store(MinHook::create_hook(delete, on_delete as *mut c_void)?, Release);
            MinHook::enable_all_hooks()
        };
        place().map_err(|_| Reason::Broken)
    }
}

unsafe extern "system" fn on_swap(dc: HDC) -> BOOL {
    let recorded = stopped().is_none() && guarded(|| render::before_swap(dc)) == Some(true);
    let result = transmute::<*mut c_void, Swap>(SWAP.load(Acquire))(dc);
    if recorded {
        guarded(render::after_swap);
    }
    result
}

unsafe extern "system" fn on_delete(context: HGLRC) -> BOOL {
    guarded(|| render::before_delete(context));
    transmute::<*mut c_void, Delete>(DELETE.load(Acquire))(context)
}

/// A mistake of ours must not reach the game.
fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    let result = catch_unwind(AssertUnwindSafe(work)).ok();
    if let (None, Some(link)) = (&result, LINK.get()) {
        crate::stop(link, Reason::Broken);
    }
    result
}
