//! A hidden window in which Windows mirrors the game, the way it draws previews in the taskbar.
//!
//! Recording this window instead of the screen leaves the game alone. A game that fills the screen
//! hands its pictures straight to the screen. Duplicating the screen, or the yellow border that
//! Windows 10 draws around whatever is captured, ends that: Windows then has to put every refresh
//! together itself, which costs a small graphics chip up to half of the game's frames. With the
//! mirror the border is drawn where nobody sees it, Windows draws one extra picture per recorded
//! frame, and nothing but the game can get into the clip.

use crate::convert::place;
use crate::sysinfo::use_real_pixels_here;
use crate::{Context, Error, Result};
use std::sync::mpsc::sync_channel;
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Far outside of every screen.
const NOWHERE: i32 = -30_000;

/// Asks the window's thread to fit the game in again after its size changed.
const FIT: u32 = WM_APP;

pub struct Mirror {
    window: isize,
    game: isize,
    size: (u32, u32),
    client: (u32, u32),
    thread: Option<JoinHandle<()>>,
}

impl Mirror {
    /// Mirrors the picture area of a game's window into a window of the given size.
    pub fn open(game: isize, size: (u32, u32)) -> Result<Mirror> {
        let client = picture_size(game)?;
        let (tx, rx) = sync_channel(1);
        // A window belongs to the thread that made it, and that thread has to answer Windows.
        let thread = std::thread::Builder::new().name("cliper-mirror".into()).spawn(move || unsafe {
            use_real_pixels_here();
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            match create(HWND(game as _), size) {
                Err(e) => drop(tx.send(Err(e))),
                Ok((window, thumbnail)) => {
                    fit(thumbnail, client, size);
                    if tx.send(Ok(window.0 as isize)).is_err() {
                        let _ = DestroyWindow(window); // nobody waited that long
                    }
                    let mut m = MSG::default();
                    while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                        if m.message == FIT {
                            fit(thumbnail, (m.wParam.0 as u32, m.lParam.0 as u32), size);
                        } else {
                            DispatchMessageW(&m);
                        }
                    }
                    let _ = DwmUnregisterThumbnail(thumbnail);
                }
            }
            if com.is_ok() {
                CoUninitialize();
            }
        })?;
        // Usually this takes a few milliseconds, but the taskbar has a say in it, and may hang.
        let window = rx.recv_timeout(Duration::from_secs(3)).map_err(|_| Error::new("The hidden window could not be made"))??;
        Ok(Mirror { window, game, size, client, thread: Some(thread) })
    }

    pub fn window(&self) -> HWND {
        HWND(self.window as _)
    }

    /// Where the game's picture is on the screen, and where it is in this window.
    pub fn places(&self) -> (RECT, RECT) {
        (at(self.game, self.client), place(self.client, self.size))
    }

    /// Follows the game's size. An error means there is nothing to see any more: closed, hidden or
    /// minimised. Without this check a closed game would end every clip with a black second.
    pub fn follow(&mut self) -> Result<()> {
        let now = picture_size(self.game)?;
        if now != self.client {
            self.client = now;
            unsafe { PostMessageW(Some(self.window()), FIT, WPARAM(now.0 as usize), LPARAM(now.1 as isize))? };
        }
        Ok(())
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        let _ = unsafe { PostMessageW(Some(self.window()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The size of a window's content, without title bar and borders, or why there is nothing to see.
/// These calls only read what Windows knows about the window and cost next to nothing.
pub fn picture_size(game: isize) -> Result<(u32, u32)> {
    let game = HWND(game as _);
    let mut client = RECT::default();
    unsafe {
        if !IsWindow(Some(game)).as_bool() {
            return Err(Error::new("The game was closed"));
        }
        if IsIconic(game).as_bool() || !IsWindowVisible(game).as_bool() {
            return Err(Error::new("The game is minimised"));
        }
        GetClientRect(game, &mut client).ctx("looking at the game's window")?;
    }
    if client.right <= 0 || client.bottom <= 0 {
        return Err(Error::new("The game's window is empty"));
    }
    Ok((client.right as u32, client.bottom as u32))
}

/// The part of the screen, or of all screens together, that a window's content takes up.
pub fn place_of(game: isize) -> Option<RECT> {
    picture_size(game).ok().map(|size| at(game, size))
}

fn at(game: isize, (w, h): (u32, u32)) -> RECT {
    let mut at = POINT::default();
    let _ = unsafe { ClientToScreen(HWND(game as _), &mut at) };
    RECT { left: at.x, top: at.y, right: at.x + w as i32, bottom: at.y + h as i32 }
}

unsafe extern "system" fn on_message(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        // Windows brings stray windows back into view when screens come and go. Not this one.
        WM_WINDOWPOSCHANGING => {
            let p = &mut *(l.0 as *mut WINDOWPOS);
            (p.x, p.y) = (NOWHERE, NOWHERE);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}

unsafe fn create(game: HWND, size: (u32, u32)) -> Result<(HWND, isize)> {
    let module = GetModuleHandleW(None)?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(on_message),
        hInstance: module.into(),
        lpszClassName: w!("CliperMirror"),
        hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
        ..Default::default()
    };
    RegisterClassW(&class);
    // Windows 10 refuses to capture a window that could not have a taskbar button, so this one has
    // to be an "app window". Being "not activatable" keeps it from ever coming to the front.
    let ex = WS_EX_APPWINDOW | WS_EX_NOACTIVATE;
    let window = CreateWindowExW(ex, class.lpszClassName, w!("Cliper"), WS_POPUP, NOWHERE, NOWHERE, size.0 as i32, size.1 as i32, None, None, Some(module.into()), None)?;
    // Takes the button away again, and the entry in Alt+Tab with it, before anybody could see them.
    if let Ok(bar) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
        let _ = bar.HrInit().and_then(|_| bar.DeleteTab(window));
    }
    let corners = DWMWCP_DONOTROUND;
    let _ = DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corners).cast(), 4);
    let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
    let thumbnail = DwmRegisterThumbnail(window, game).ctx("mirroring the game")?;
    Ok((window, thumbnail))
}

/// Puts the game's picture into the window, as large as it fits without distorting it.
unsafe fn fit(thumbnail: isize, client: (u32, u32), size: (u32, u32)) {
    let p = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: place(client, size),
        opacity: 255,
        fVisible: true.into(),
        fSourceClientAreaOnly: true.into(),
        ..Default::default()
    };
    let _ = DwmUpdateThumbnailProperties(thumbnail, &p);
}
