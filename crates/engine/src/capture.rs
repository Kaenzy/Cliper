//! Gets the newest picture as a GPU texture, without ever copying it through the CPU. There are
//! three sources, one for each `Route`. When one is in doubt, a `Witness` takes a second look.

mod witness;

pub use witness::Witness;

use crate::clock::{self, Ticker, MILLI, SECOND};
use crate::engine::Target;
use crate::gpu::{Gpu, Monitor};
use crate::mirror::Mirror;
use crate::pointer::{Asked, Delivered, Pointer};
use crate::route::Route;
use crate::{Context, Error, Result};
use std::collections::VecDeque;
use std::sync::Arc;
use windows::core::Interface;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{CloseHandle, E_INVALIDARG, HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

pub struct Image<'a> {
    pub texture: &'a ID3D11Texture2D,
    /// The part of the texture that is recorded.
    pub area: RECT,
    /// The mouse pointer, if it still has to be drawn.
    pub pointer: Option<Pointer>,
    /// Whether the picture itself is new, and not just the pointer or a small corner.
    pub moved: bool,
}

pub enum Grab<'a> {
    /// Valid until the next grab.
    New(Image<'a>),
    /// Nothing changed.
    Same,
}

pub trait Source {
    /// How long before a picture is due it should be asked for.
    fn lead(&self) -> i64 {
        0
    }

    /// Returns the newest picture and waits a moment if it is still on its way. An error means that
    /// the source is gone (screen mode changed, driver restarted) and has to be opened again.
    fn grab(&mut self) -> Result<Grab<'_>>;

    /// The picture that was handed out last has been used.
    fn done(&mut self) {}

    /// The game's window moved to another part of the screen.
    fn follow(&mut self, _area: Option<RECT>) {}

    /// The picture that was handed out last, and where the game is in it. Only for the mirror,
    /// because nobody ever doubts the others.
    fn current(&self) -> Option<(&ID3D11Texture2D, RECT)> {
        None
    }
}

/// Opens a source for pictures that will be recorded with the size `out`.
pub fn open(route: Route, gpu: &Gpu, monitor: &Monitor, target: &Target, out: (u32, u32), fps: u32) -> Result<Box<dyn Source>> {
    Ok(match route {
        Route::Mirror => Box::new(Mirrored::new(gpu, monitor, target.window.unwrap_or_default(), out, fps)?),
        Route::Duplication => Box::new(Duplication::new(gpu, monitor, target.area, fps)?),
        Route::Screen => Box::new(Screen::new(gpu, monitor, target.area, fps)?),
    })
}

/// How long to wait for a picture that is asked for when it is due. The rest of the time is for
/// the encoder.
fn patience(fps: u32) -> i64 {
    SECOND / fps as i64 * 3 / 4
}

/// Decides when to ask Windows for the next picture, which it then prepares with one of the next
/// refreshes of the screen. On screens that are much faster than the video we ask as late as
/// possible, because refreshes that nobody would record then cost nothing.
struct Pace {
    late: bool,
    /// How many turns in a row had nothing new.
    missed: u32,
    /// For how many more pictures to ask as early as possible.
    hurry: u32,
}

/// About ten seconds.
const HURRY: u32 = 600;

impl Pace {
    fn new(hz: u32, fps: u32) -> Pace {
        Pace { late: hz as f64 >= fps as f64 * 1.5, missed: 0, hurry: 0 }
    }

    fn nothing_new(&mut self) {
        self.missed += 1;
    }

    /// There is a new picture. True if the next one should be asked for as soon as this one has
    /// been used.
    fn picture(&mut self) -> bool {
        match std::mem::take(&mut self.missed) {
            0 => {}
            // Just one turn too late, so the graphics chip is busy. Asked for as usual, the next
            // picture would miss its turn as well, and every other one would be lost. Asking early
            // makes the pictures a little older, so that ends after a while.
            1 => self.hurry = HURRY,
            // The game stood still. It may go on at any moment.
            _ => self.hurry = self.hurry.max(1),
        }
        let early = self.hurry > 0;
        self.hurry = self.hurry.saturating_sub(1);
        early || !self.late
    }
}

/// `area` if it lies within the picture, otherwise the whole picture. A screen can shrink before
/// the app notices where the game went.
fn within(area: Option<RECT>, size: (u32, u32)) -> RECT {
    let full = RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
    area.filter(|a| a.left >= 0 && a.top >= 0 && a.right <= full.right && a.bottom <= full.bottom).unwrap_or(full)
}

pub fn size_of_rect(r: RECT) -> (u32, u32) {
    ((r.right - r.left) as u32, (r.bottom - r.top) as u32)
}

// ---------------------------------------------------------------------------------------------
// The mirrored game

struct Mirrored {
    frames: Frames,
    mirror: Mirror,
    pointer: Asked,
    /// The pointer in the picture that was handed out last.
    drawn: Option<Pointer>,
}

impl Mirrored {
    fn new(gpu: &Gpu, monitor: &Monitor, game: isize, out: (u32, u32), fps: u32) -> Result<Mirrored> {
        let mirror = Mirror::open(game, out)?;
        let item = item_of(mirror.window())?;
        Ok(Mirrored { frames: Frames::start(gpu, item, monitor.hz, fps)?, mirror, pointer: Asked::new(&gpu.device), drawn: None })
    }
}

/// Makes one of our own windows available for capture.
fn item_of(window: HWND) -> Result<GraphicsCaptureItem> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ctx("capturing the mirror")?;
    let mut tries = 0;
    loop {
        match unsafe { interop.CreateForWindow(window) } {
            // Windows 10 only accepts windows the desktop has heard of, and that takes a moment.
            Err(e) if e.code() == E_INVALIDARG && tries < 20 => tries += 1,
            r => return r.ctx("capturing the mirror"),
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

impl Source for Mirrored {
    fn lead(&self) -> i64 {
        self.frames.lead
    }

    fn grab(&mut self) -> Result<Grab<'_>> {
        let moved = self.frames.next()?;
        // Looked at after the picture, because a game that closes leaves a black one behind.
        self.mirror.follow()?;
        let (from, to) = self.mirror.places();
        let pointer = self.pointer.over(from, to);
        if !moved && pointer == self.drawn {
            return Ok(Grab::Same);
        }
        let Some(texture) = self.frames.newest() else { return Ok(Grab::Same) };
        self.drawn = pointer.clone();
        Ok(Grab::New(Image { texture, area: within(None, self.frames.size), pointer, moved }))
    }

    fn current(&self) -> Option<(&ID3D11Texture2D, RECT)> {
        self.frames.newest().map(|t| (t, self.mirror.places().1))
    }
}

// ---------------------------------------------------------------------------------------------
// Desktop Duplication

struct Duplication {
    dup: IDXGIOutputDuplication,
    size: (u32, u32),
    area: RECT,
    held: bool,
    /// Whether there was an image yet. The first thing to arrive may be just the pointer, on an
    /// image that is still black.
    started: bool,
    pace: Pace,
    /// Whether to hand the image back as soon as it has been used.
    early: bool,
    /// How long to wait for a new image, in milliseconds.
    patience: u32,
    frame: Option<ID3D11Texture2D>,
    pointer: Delivered,
    changed: Vec<RECT>,
}

impl Duplication {
    fn new(gpu: &Gpu, monitor: &Monitor, area: Option<RECT>, fps: u32) -> Result<Duplication> {
        let dup = unsafe { monitor.output.DuplicateOutput(&gpu.device) }.ctx("capturing the screen")?;
        let mode = unsafe { dup.GetDesc() }.ModeDesc;
        let size = (mode.Width, mode.Height);
        Ok(Duplication {
            dup,
            size,
            area: within(area, size),
            held: false,
            started: false,
            pace: Pace::new(monitor.hz, fps),
            early: false,
            patience: (patience(fps) / MILLI) as u32,
            frame: None,
            pointer: Delivered::new(&gpu.device),
            changed: Vec::new(),
        })
    }

    /// Hands the image back to Windows.
    fn release(&mut self) -> Result<()> {
        if std::mem::take(&mut self.held) {
            self.frame = None;
            unsafe { self.dup.ReleaseFrame()? };
        }
        Ok(())
    }

    /// How much of the recorded area is new, from 0 to 1.
    unsafe fn change(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO) -> f64 {
        let n = info.TotalMetadataBufferSize as usize;
        self.changed.resize(n.div_ceil(size_of::<RECT>()), RECT::default());
        let mut used = 0;
        if n == 0 || self.dup.GetFrameDirtyRects(n as u32, self.changed.as_mut_ptr(), &mut used).is_err() {
            return 1.0;
        }
        share(&self.changed[..used as usize / size_of::<RECT>()], self.area)
    }
}

/// The part of `area` that the rectangles cover. A little too much where they overlap.
fn share(rects: &[RECT], area: RECT) -> f64 {
    let covered = |r: &RECT| {
        let w = r.right.min(area.right) - r.left.max(area.left);
        let h = r.bottom.min(area.bottom) - r.top.max(area.top);
        w.max(0) as i64 * h.max(0) as i64
    };
    let (w, h) = size_of_rect(area);
    rects.iter().map(covered).sum::<i64>() as f64 / (w as f64 * h as f64).max(1.0)
}

impl Source for Duplication {
    fn grab(&mut self) -> Result<Grab<'_>> {
        self.release()?;
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            // While we hold an image Windows keeps the next one back, until the next refresh after
            // we handed it over.
            match self.dup.AcquireNextFrame(self.patience, &mut info, &mut res) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    self.pace.nothing_new();
                    return Ok(Grab::Same);
                }
                r => r?,
            }
            self.held = true;
            let before = self.pointer.current();
            self.pointer.update(&self.dup, &info)?;
            let pointer = self.pointer.current();
            let new = info.LastPresentTime != 0;
            self.started |= new;
            // The pointer does not wait for a refresh, so it can come alone and before the image. If we
            // held on to it, we would miss that one too.
            self.early = !new || self.pace.picture();
            if !new {
                self.pace.nothing_new();
            }
            // What happens next to the game is none of our business.
            let change = if new { self.change(&info) } else { 0.0 };
            if !self.started || (change == 0.0 && pointer == before) {
                self.done();
                return Ok(Grab::Same);
            }
            let tex: ID3D11Texture2D = res.ok_or_else(|| Error::new("No image received"))?.cast()?;
            Ok(Grab::New(Image { texture: self.frame.insert(tex), area: self.area, pointer, moved: change > 0.5 }))
        }
    }

    fn done(&mut self) {
        if self.early {
            // If that fails, the screen is gone, and the next grab says so.
            let _ = self.release();
        }
    }

    fn follow(&mut self, area: Option<RECT>) {
        self.area = within(area, self.size);
    }
}

// ---------------------------------------------------------------------------------------------
// Windows Graphics Capture

struct Screen {
    frames: Frames,
    area: RECT,
}

impl Screen {
    fn new(gpu: &Gpu, monitor: &Monitor, area: Option<RECT>, fps: u32) -> Result<Screen> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ctx("capturing the screen")?;
        let item = unsafe { interop.CreateForMonitor(monitor.handle).ctx("capturing the screen")? };
        let frames = Frames::start(gpu, item, monitor.hz, fps)?;
        Ok(Screen { area: within(area, frames.size), frames })
    }
}

impl Source for Screen {
    fn lead(&self) -> i64 {
        self.frames.lead
    }

    fn grab(&mut self) -> Result<Grab<'_>> {
        let new = self.frames.next()?;
        // Windows draws the pointer into these pictures by itself.
        Ok(match self.frames.newest().filter(|_| new) {
            Some(texture) => Grab::New(Image { texture, area: self.area, pointer: None, moved: true }),
            None => Grab::Same,
        })
    }

    fn follow(&mut self, area: Option<RECT>) {
        self.area = within(area, self.frames.size);
    }
}

/// Pictures of a window or a screen, as Windows draws them for us. It can only draw while it has an
/// empty buffer, so handing one back asks for the next picture.
struct Frames {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    arrived: Arc<Event>,
    timer: Ticker,
    size: (u32, u32),
    /// The buffers we hold, oldest first. The last one is the current picture.
    held: VecDeque<(Direct3D11CaptureFrame, ID3D11Texture2D)>,
    pace: Pace,
    /// How long before it is due to ask for a picture, and how long to wait for it then.
    lead: i64,
    patience: i64,
}

/// Set by Windows, on another thread, when a picture is ready.
struct Event(HANDLE);

unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Frames {
    fn start(gpu: &Gpu, item: GraphicsCaptureItem, hz: u32, fps: u32) -> Result<Frames> {
        let pace = Pace::new(hz, fps);
        // A picture is drawn with the first refresh after we handed back a buffer, and arrives when
        // the graphics chip is done with it.
        let (lead, patience) = if pace.late {
            let lead = SECOND / hz as i64 * 5 / 4;
            (lead, lead + 4 * MILLI)
        } else {
            (0, patience(fps))
        };
        unsafe {
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&gpu.device.cast::<IDXGIDevice>()?)?.cast()?;
            let size = item.Size()?;
            let buffers = if pace.late { 2 } else { 3 };
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, buffers, size)?;
            let arrived = Arc::new(Event(CreateEventW(None, false, false, None)?));
            let event = arrived.clone();
            pool.FrameArrived(&TypedEventHandler::new(move |_, _| SetEvent(event.0)))?;
            let session = pool.CreateCaptureSession(&item)?;
            // Not available on Windows 10, which draws a yellow border around whatever is captured.
            let _ = session.SetIsBorderRequired(false);
            // Windows 11 24H2 can limit the rate by itself. We ask for that only if we do not do it.
            let _ = session.SetMinUpdateInterval(TimeSpan { Duration: if pace.late { MILLI } else { SECOND / fps as i64 * 3 / 4 } });
            session.StartCapture().ctx("starting the capture")?;
            Ok(Frames { pool, session, arrived, timer: Ticker::new()?, size: (size.Width as u32, size.Height as u32), held: VecDeque::new(), pace, lead, patience })
        }
    }

    fn newest(&self) -> Option<&ID3D11Texture2D> {
        self.held.back().map(|(_, t)| t)
    }

    /// Takes the pictures that are ready. False if there are none.
    fn take(&mut self) -> Result<bool> {
        let mut new = false;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            let s = f.ContentSize()?;
            if (s.Width as u32, s.Height as u32) != self.size {
                return Err(Error::new("The screen size changed"));
            }
            let texture = unsafe { f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
            self.held.push_back((f, texture));
            new = true;
        }
        Ok(new)
    }

    /// Hands back everything but the current picture, so that Windows can draw the next.
    fn give_back(&mut self) {
        while self.held.len() > 1 {
            self.held.pop_front();
        }
    }

    /// Makes the next picture the current one. False if nothing changed.
    fn next(&mut self) -> Result<bool> {
        if !self.take()? {
            self.give_back();
            let until = clock::now() + self.patience;
            while !self.take()? {
                if !self.timer.wait_for(self.arrived.0, until) {
                    self.pace.nothing_new();
                    return Ok(false);
                }
            }
        }
        if self.pace.picture() {
            self.give_back();
        }
        Ok(true)
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        self.held.clear();
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Clips a window's area to its monitor, in monitor coordinates. `None` means the whole screen.
pub fn crop(window: RECT, monitor: RECT) -> Option<RECT> {
    let r = RECT {
        left: (window.left.max(monitor.left) - monitor.left) & !1,
        top: (window.top.max(monitor.top) - monitor.top) & !1,
        right: (window.right.min(monitor.right) - monitor.left) & !1,
        bottom: (window.bottom.min(monitor.bottom) - monitor.top) & !1,
    };
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let whole = r.left <= 2 && r.top <= 2 && w >= monitor.right - monitor.left - 4 && h >= monitor.bottom - monitor.top - 4;
    (w >= 160 && h >= 120 && !whole).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn crops_to_the_visible_part_of_a_window() {
        let screen = rect(1920, -470, 4480, 970);
        assert_eq!(crop(screen, screen), None, "a fullscreen game uses the whole screen");
        assert_eq!(crop(rect(2020, -370, 3300, 350), screen), Some(rect(100, 100, 1380, 820)));
        assert_eq!(crop(rect(1800, -500, 2520, 0), screen), Some(rect(0, 0, 600, 470)));
        assert_eq!(crop(rect(0, 0, 100, 100), screen), None, "a window on another screen is ignored");
    }

    #[test]
    fn asks_late_unless_that_loses_pictures() {
        let mut pace = Pace::new(120, 60);
        assert!((0..100).all(|_| !pace.picture()), "all on time");
        pace.nothing_new();
        assert!((0..HURRY).all(|_| pace.picture()), "one turn too late");
        assert!(!pace.picture(), "after a while asking late is tried again");
        (0..30).for_each(|_| pace.nothing_new());
        assert!(pace.picture() && !pace.picture(), "the game stood still");
        assert!(Pace::new(60, 60).picture(), "no refresh to spare");
    }

    #[test]
    fn an_area_that_no_longer_fits_is_ignored() {
        assert_eq!(within(Some(rect(100, 100, 900, 700)), (1920, 1080)), rect(100, 100, 900, 700));
        assert_eq!(within(Some(rect(1000, 100, 1900, 700)), (1280, 720)), rect(0, 0, 1280, 720));
    }

    #[test]
    fn measures_how_much_of_the_game_changed() {
        let game = rect(100, 100, 300, 200);
        assert_eq!(share(&[game], game), 1.0);
        assert_eq!(share(&[rect(0, 0, 200, 1080)], game), 0.5);
        assert_eq!(share(&[rect(400, 0, 500, 1080)], game), 0.0, "another window next to it");
    }
}
