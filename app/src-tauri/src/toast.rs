//! The small "Clip saved" note and its sound. Drawn natively, because the dashboard is not loaded
//! while playing. It never takes focus, lets clicks through and does not appear in recordings.

use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::{waveOutGetNumDevs, PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Mood {
    Good,
    Bad,
}

pub struct Toast {
    pub title: String,
    pub detail: String,
    pub mood: Mood,
}

pub struct Toaster(mpsc::Sender<Toast>);

impl Toaster {
    pub fn start() -> Toaster {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || unsafe {
            // The first sound and the first note load drivers and fonts. That takes about 50 ms and
            // should not happen in the middle of a game.
            waveOutGetNumDevs();
            sound(Mood::Good);
            sound(Mood::Bad);
            let mut pen = Pen::new();
            if let Ok(p) = &pen {
                let _ = p.draw(&Toast { title: "Cliper".into(), detail: "0123456789".into(), mood: Mood::Good }, 1.0);
            }
            let mut next = rx.recv().ok();
            while let Some(t) = next {
                if pen.is_err() {
                    pen = Pen::new();
                }
                let early = match &pen {
                    Ok(p) => show(&t, p, &rx).unwrap_or(None),
                    Err(_) => None,
                };
                next = early.or_else(|| rx.recv().ok());
            }
        });
        Toaster(tx)
    }

    pub fn show(&self, title: impl Into<String>, detail: impl Into<String>, mood: Mood) {
        let _ = self.0.send(Toast { title: title.into(), detail: detail.into(), mood });
    }
}

const WIDTH: f32 = 296.0;
const HEIGHT: f32 = 60.0;
const FADE: f32 = 0.14;
const STAY: f32 = 2.2;
/// Long enough to read two words and a number.
const STAY_SHORT: f32 = 1.2;

/// How opaque a note is after some seconds, or `None` when its time is over.
///
/// Usually Windows hands the pictures of a full-screen game straight to the screen. While anything
/// lies above the game, it has to put every one of them together itself, and that costs frames. So
/// there a note appears at once, stands still and is gone soon. Bad news stay long enough to read.
fn opacity(secs: f32, mood: Mood, over_game: bool) -> Option<u8> {
    let (fade, stay) = match (over_game, mood) {
        (true, Mood::Good) => (0.0, STAY_SHORT),
        (true, Mood::Bad) => (0.0, STAY),
        _ => (FADE, STAY),
    };
    let left = stay + 2.0 * fade - secs;
    let part = if fade > 0.0 { secs.min(left) / fade } else { 1.0 };
    (left > 0.0).then_some((part.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Whether the program in front leaves nothing of the screen visible. The desktop does not count.
unsafe fn fills_screen(front: HWND, screen: &RECT) -> bool {
    let mut r = RECT::default();
    let mut class = [0; 16];
    let n = GetClassNameW(front, &mut class) as usize;
    let covers = GetWindowRect(front, &mut r).is_ok() && r.left <= screen.left && r.top <= screen.top && r.right >= screen.right && r.bottom >= screen.bottom;
    // A maximized window with a hidden taskbar is as big, but has a title bar.
    let plain = GetWindowLongPtrW(front, GWL_STYLE) as u32 & WS_CAPTION.0 != WS_CAPTION.0;
    covers && plain && !["Progman", "WorkerW"].contains(&String::from_utf16_lossy(&class[..n]).as_str())
}

/// Shows one note. Returns the next one early if it arrives in the meantime.
unsafe fn show(t: &Toast, pen: &Pen, rx: &mpsc::Receiver<Toast>) -> Result<Option<Toast>> {
    static CLASS: OnceLock<u16> = OnceLock::new();
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }
    CLASS.get_or_init(|| RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("CliperToast"), ..Default::default() }));

    // On the screen where the user is playing.
    let front = GetForegroundWindow();
    let monitor = MonitorFromWindow(front, MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(monitor, &mut info);
    let area = info.rcMonitor;
    let over_game = fills_screen(front, &area);
    let mut dpi = (96, 96);
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi.0, &mut dpi.1);
    let scale = dpi.0.max(96) as f32 / 96.0;
    let picture = pen.draw(t, scale)?;
    let size = picture.size;
    let margin = (20.0 * scale) as i32;
    let at = POINT { x: area.right - size.cx - margin, y: area.top + margin };

    let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    let window = CreateWindowExW(ex, w!("CliperToast"), w!(""), WS_POPUP, at.x, at.y, size.cx, size.cy, None, None, None, None)?;
    let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
    let began = Instant::now();
    let mut shown = None;
    let mut next = None;
    while let (Some(alpha), None) = (opacity(began.elapsed().as_secs_f32(), t.mood, over_game), &next) {
        if shown != Some(alpha) {
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let _ = UpdateLayeredWindow(window, None, Some(&at), Some(&size), Some(picture.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA);
            if shown.replace(alpha).is_none() {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            }
        }
        let mut m = MSG::default();
        while PeekMessageW(&mut m, Some(window), 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&m);
        }
        next = rx.recv_timeout(Duration::from_millis(if alpha < 255 { 12 } else { 60 })).ok();
    }
    let _ = DestroyWindow(window);
    Ok(next)
}

/// A picture in memory.
struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    size: SIZE,
}

impl Picture {
    unsafe fn new(size: SIZE) -> Result<Picture> {
        let dc = CreateCompatibleDC(None);
        let mut head = BITMAPINFO::default();
        head.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size.cx, biHeight: -size.cy, biPlanes: 1, biBitCount: 32, ..Default::default() };
        match CreateDIBSection(Some(dc), &head, DIB_RGB_COLORS, &mut std::ptr::null_mut(), None, 0) {
            Ok(bitmap) => Ok(Picture { dc, bitmap, before: SelectObject(dc, bitmap.into()), size }),
            Err(e) => {
                let _ = DeleteDC(dc);
                Err(e)
            }
        }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
    let c = |shift: u32| (hex >> shift & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a }
}

/// What drawing needs. Making it takes longer than drawing a note, so it is kept.
struct Pen {
    paper: ID2D1DCRenderTarget,
    title: IDWriteTextFormat,
    detail: IDWriteTextFormat,
}

impl Pen {
    unsafe fn new() -> Result<Pen> {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let paper = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, // no graphics work next to a running game
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            ..Default::default()
        })?;
        let writer: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let text = |weight, size: f32| -> Result<IDWriteTextFormat> {
            let f = writer.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let dots = writer.CreateEllipsisTrimmingSign(&f)?;
            f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots)?;
            Ok(f)
        };
        Ok(Pen { paper, title: text(DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?, detail: text(DWRITE_FONT_WEIGHT_NORMAL, 12.0)? })
    }

    unsafe fn draw(&self, t: &Toast, scale: f32) -> Result<Picture> {
        let size = SIZE { cx: (WIDTH * scale).ceil() as i32, cy: (HEIGHT * scale).ceil() as i32 };
        let picture = Picture::new(size)?;
        let rt = &self.paper;
        rt.BindDC(picture.dc, &RECT { left: 0, top: 0, right: size.cx, bottom: size.cy })?;
        rt.SetDpi(96.0 * scale, 96.0 * scale);
        let brush = |c| rt.CreateSolidColorBrush(&c, None);
        let mark = brush(if t.mood == Mood::Good { rgb(0x3DD68C, 1.0) } else { rgb(0xF2726F, 1.0) })?;

        rt.BeginDraw();
        rt.Clear(None);
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let card = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: 0.5, top: 0.5, right: WIDTH - 0.5, bottom: HEIGHT - 0.5 }, radiusX: 10.0, radiusY: 10.0 };
        rt.FillRoundedRectangle(&card, &brush(rgb(0x131416, 0.97))?);
        rt.DrawRoundedRectangle(&card, &brush(rgb(0xFFFFFF, 0.10))?, 1.0, None);
        let p = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
        if t.mood == Mood::Good {
            rt.DrawLine(p(19.0, 30.5), p(24.5, 36.0), &mark, 2.4, None);
            rt.DrawLine(p(23.7, 36.0), p(33.5, 24.5), &mark, 2.4, None);
        } else {
            rt.DrawLine(p(26.0, 21.5), p(26.0, 32.0), &mark, 2.6, None);
            rt.FillEllipse(&D2D1_ELLIPSE { point: p(26.0, 37.0), radiusX: 1.6, radiusY: 1.6 }, &mark);
        }
        let line = |s: &str, f: &IDWriteTextFormat, top: f32, c: D2D1_COLOR_F| -> Result<()> {
            let s: Vec<u16> = s.encode_utf16().collect();
            let r = D2D_RECT_F { left: 48.0, top, right: WIDTH - 14.0, bottom: top + 22.0 };
            rt.DrawText(&s, f, &r, &brush(c)?, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            Ok(())
        };
        let one_line = t.detail.is_empty();
        line(&t.title, &self.title, if one_line { 20.0 } else { 11.0 }, rgb(0xF1F2F3, 1.0))?;
        if !one_line {
            line(&t.detail, &self.detail, 30.0, rgb(0xA6ABB0, 1.0))?;
        }
        rt.EndDraw(None, None)?;
        Ok(picture)
    }
}

/// Plays a short, quiet sound: two rising notes for good news, one low note otherwise.
pub fn chime(mood: Mood) {
    // The samples live as long as the program, as Windows requires for sounds played in passing.
    let _ = unsafe { PlaySoundW(PCWSTR(sound(mood).as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

fn sound(mood: Mood) -> &'static [u8] {
    static GOOD: OnceLock<Vec<u8>> = OnceLock::new();
    static BAD: OnceLock<Vec<u8>> = OnceLock::new();
    match mood {
        Mood::Good => GOOD.get_or_init(|| tune(&[(880.0, 0.07), (1318.5, 0.16)])),
        Mood::Bad => BAD.get_or_init(|| tune(&[(247.0, 0.20)])),
    }
}

fn tune(notes: &[(f32, f32)]) -> Vec<u8> {
    const RATE: f32 = 44_100.0;
    let mut pcm = Vec::new();
    for (hz, secs) in notes {
        let n = (secs * RATE) as usize;
        for i in 0..n {
            let t = i as f32 / RATE;
            let attack = (t / 0.004).min(1.0);
            let release = ((n - i) as f32 / RATE / 0.012).min(1.0);
            let wave = (t * hz * std::f32::consts::TAU).sin() + 0.18 * (t * hz * 2.0 * std::f32::consts::TAU).sin();
            pcm.extend(((wave * attack * release * (-t * 11.0).exp() * 0.13 * 32767.0) as i16).to_le_bytes());
        }
    }
    let mut wav = Vec::with_capacity(44 + pcm.len());
    let n = pcm.len() as u32;
    wav.extend(b"RIFF");
    wav.extend((36 + n).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    for v in [1u16, 1] {
        wav.extend(v.to_le_bytes());
    }
    for v in [RATE as u32, RATE as u32 * 2] {
        wav.extend(v.to_le_bytes());
    }
    for v in [2u16, 16] {
        wav.extend(v.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(n.to_le_bytes());
    wav.extend(pcm);
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_stand_still_over_a_game() {
        let changes = |mood, over_game| {
            let steps: Vec<_> = (0..400).map_while(|i| opacity(i as f32 / 100.0, mood, over_game)).collect();
            (1 + steps.windows(2).filter(|w| w[0] != w[1]).count(), steps[0], steps.len() as f32 / 100.0)
        };
        assert_eq!(changes(Mood::Good, true), (1, 255, 1.2));
        assert_eq!(changes(Mood::Bad, true), (1, 255, 2.2));
        let (updates, first, secs) = changes(Mood::Good, false);
        assert!(updates > 20 && first == 0 && (2.4..2.5).contains(&secs), "elsewhere they fade: {updates}, {first}, {secs}");
    }

    #[test]
    fn notes_stay_inside_their_card() {
        let pen = unsafe { Pen::new() }.unwrap();
        for scale in [1.0, 1.5] {
            let t = Toast { title: "Clip saved".into(), detail: "A game with a very long name, longer than any card, 30 s".into(), mood: Mood::Good };
            let began = Instant::now();
            let p = unsafe { pen.draw(&t, scale) }.unwrap();
            println!("drawn in {:.2?}", began.elapsed());
            assert_eq!((p.size.cx, p.size.cy), ((296.0 * scale) as i32, (60.0 * scale) as i32));
            let light = |x: f32, y: f32| unsafe { GetPixel(p.dc, (x * scale) as i32, (y * scale) as i32) }.0 & 255;
            let lit = |x: std::ops::Range<i32>, y: std::ops::Range<i32>| x.flat_map(|x| y.clone().map(move |y| (x, y))).filter(|(x, y)| light(*x as f32, *y as f32) > 120).count();
            assert_eq!(light(0.0, 0.0), 0, "the corners are round");
            assert!(lit(48..130, 12..30) > 60, "the title is there");
            assert!(lit(48..282, 32..48) > 200, "the detail is there");
            assert_eq!(lit(284..295, 2..58), 0, "the text ends before the edge");
        }
    }
}
