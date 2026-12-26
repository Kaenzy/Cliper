//! The mouse pointer. Windows draws it above everything else by itself, so captured images come
//! without it and it has to be added. Games that hide it (most shooters) cost nothing extra.

use crate::Result;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone)]
pub struct Pointer {
    pub image: ID3D11ShaderResourceView,
    /// Position on the captured image, in pixels.
    pub at: RECT,
}

impl PartialEq for Pointer {
    fn eq(&self, other: &Pointer) -> bool {
        self.at == other.at && self.image == other.image
    }
}

/// A pointer picture that is ready to be drawn.
struct Shape {
    image: ID3D11ShaderResourceView,
    size: (i32, i32),
}

impl Shape {
    /// `None` for a picture without a single visible pixel. Many games hide the pointer that way.
    fn new(device: &ID3D11Device, (px, w, h): (Vec<u32>, u32, u32)) -> Result<Option<Shape>> {
        if px.iter().all(|p| *p == 0) {
            return Ok(None);
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
        let (mut t, mut v) = (None, None);
        unsafe {
            device.CreateTexture2D(&desc, Some(&data), Some(&mut t))?;
            device.CreateShaderResourceView(&t.unwrap(), None, Some(&mut v))?;
        }
        Ok(Some(Shape { image: v.unwrap(), size: (w as i32, h as i32) }))
    }
}

/// The pointer as Desktop Duplication delivers it, next to the image.
pub struct Delivered {
    device: ID3D11Device,
    visible: bool,
    at: POINT,
    shape: Option<Shape>,
    buf: Vec<u8>,
}

impl Delivered {
    pub fn new(device: &ID3D11Device) -> Delivered {
        Delivered { device: device.clone(), visible: false, at: POINT::default(), shape: None, buf: Vec::new() }
    }

    pub fn update(&mut self, dup: &IDXGIOutputDuplication, info: &DXGI_OUTDUPL_FRAME_INFO) -> Result<()> {
        if info.LastMouseUpdateTime != 0 {
            self.visible = info.PointerPosition.Visible.as_bool();
            self.at = info.PointerPosition.Position;
        }
        if info.PointerShapeBufferSize > 0 {
            self.buf.resize(info.PointerShapeBufferSize as usize, 0);
            let (mut need, mut shape) = (0, DXGI_OUTDUPL_POINTER_SHAPE_INFO::default());
            unsafe { dup.GetFramePointerShape(self.buf.len() as u32, self.buf.as_mut_ptr().cast(), &mut need, &mut shape)? };
            self.shape = Shape::new(&self.device, pixels(&self.buf, &shape))?;
        }
        Ok(())
    }

    pub fn current(&self) -> Option<Pointer> {
        let shape = self.shape.as_ref().filter(|_| self.visible)?;
        let (x, y) = (self.at.x, self.at.y);
        Some(Pointer { image: shape.image.clone(), at: RECT { left: x, top: y, right: x + shape.size.0, bottom: y + shape.size.1 } })
    }
}

/// The pointer as every program may ask Windows for it, for images that show only a window.
pub struct Asked {
    device: ID3D11Device,
    /// The pointer that was read last. Reading the same one for every frame would be a waste.
    handle: isize,
    shape: Option<(Shape, POINT)>,
}

impl Asked {
    pub fn new(device: &ID3D11Device) -> Asked {
        Asked { device: device.clone(), handle: 0, shape: None }
    }

    /// The pointer if it is visible above the area `from` of the screen, moved and scaled to where
    /// that area lies in the captured image, `to`.
    pub fn over(&mut self, from: RECT, to: RECT) -> Option<Pointer> {
        let mut c = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        unsafe { GetCursorInfo(&mut c).ok()? };
        let at = c.ptScreenPos;
        let inside = (from.left..from.right).contains(&at.x) && (from.top..from.bottom).contains(&at.y);
        if c.flags.0 & CURSOR_SHOWING.0 == 0 || c.hCursor.is_invalid() || !inside {
            return None;
        }
        if c.hCursor.0 as isize != self.handle {
            self.handle = c.hCursor.0 as isize;
            self.shape = unsafe { read(c.hCursor) }.and_then(|(px, tip)| Some((Shape::new(&self.device, px).ok()??, tip)));
        }
        let (shape, tip) = self.shape.as_ref()?;
        let corner = POINT { x: at.x - tip.x, y: at.y - tip.y };
        Some(Pointer { image: shape.image.clone(), at: carry(corner, shape.size, from, to) })
    }
}

/// Moves something of the given size from one area to another and scales it along.
fn carry(corner: POINT, size: (i32, i32), from: RECT, to: RECT) -> RECT {
    let x = (to.right - to.left) as f64 / (from.right - from.left).max(1) as f64;
    let y = (to.bottom - to.top) as f64 / (from.bottom - from.top).max(1) as f64;
    let left = to.left + ((corner.x - from.left) as f64 * x).round() as i32;
    let top = to.top + ((corner.y - from.top) as f64 * y).round() as i32;
    RECT { left, top, right: left + ((size.0 as f64 * x).round() as i32).max(1), bottom: top + ((size.1 as f64 * y).round() as i32).max(1) }
}

/// Reads a pointer's picture and the position of its tip.
unsafe fn read(cursor: HCURSOR) -> Option<((Vec<u32>, u32, u32), POINT)> {
    let mut icon = ICONINFO::default();
    GetIconInfo(HICON(cursor.0), &mut icon).ok()?;
    let mask = bits(icon.hbmMask, 1);
    let colour = if icon.hbmColor.is_invalid() { None } else { bits(icon.hbmColor, 32) };
    let _ = DeleteObject(icon.hbmMask.into());
    let _ = DeleteObject(icon.hbmColor.into());
    let (mask, mask_shape) = mask?;
    let tip = POINT { x: icon.xHotspot as i32, y: icon.yHotspot as i32 };
    let Some((mut px, mut shape)) = colour else {
        return Some((pixels(&mask, &mask_shape), tip));
    };
    // Old pointers have no transparency of their own. Their mask says which pixels show the screen.
    if px.chunks_exact(4).all(|p| p[3] == 0) {
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % shape.Width as usize, i / shape.Width as usize);
            let clear = mask.get(y * mask_shape.Pitch as usize + x / 8).is_some_and(|b| b >> (7 - x % 8) & 1 == 1);
            p[3] = if clear { 255 } else { 0 };
        }
        shape.Type = DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
    }
    Some((pixels(&px, &shape), tip))
}

/// The raw rows of a bitmap from top to bottom, described the way Desktop Duplication does it.
unsafe fn bits(bitmap: HBITMAP, depth: u16) -> Option<(Vec<u8>, DXGI_OUTDUPL_POINTER_SHAPE_INFO)> {
    #[repr(C)]
    struct Head {
        info: BITMAPINFOHEADER,
        colours: [RGBQUAD; 2],
    }
    let mut b = BITMAP::default();
    if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut b).cast())) == 0 || !(1..=1024).contains(&b.bmWidth) || !(1..=2048).contains(&b.bmHeight) {
        return None;
    }
    let pitch = (b.bmWidth as usize * depth as usize).div_ceil(32) * 4;
    let mut out = vec![0u8; pitch * b.bmHeight as usize];
    let info = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: b.bmWidth, biHeight: -b.bmHeight, biPlanes: 1, biBitCount: depth, ..Default::default() };
    let mut head = Head { info, colours: Default::default() };
    let screen = GetDC(None);
    let rows = GetDIBits(screen, bitmap, 0, b.bmHeight as u32, Some(out.as_mut_ptr().cast()), (&raw mut head).cast(), DIB_RGB_COLORS);
    ReleaseDC(None, screen);
    let kind = if depth == 1 { DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME } else { DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR };
    let shape = DXGI_OUTDUPL_POINTER_SHAPE_INFO { Type: kind.0 as u32, Width: b.bmWidth as u32, Height: b.bmHeight as u32, Pitch: pitch as u32, HotSpot: POINT::default() };
    (rows > 0).then_some((out, shape))
}

/// Converts the three pointer formats Windows uses into premultiplied BGRA.
fn pixels(buf: &[u8], info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO) -> (Vec<u32>, u32, u32) {
    let (w, pitch) = (info.Width, info.Pitch as usize);
    if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
        // Two stacked 1-bit masks. "Invert" pixels cannot be blended, so they become black.
        let h = info.Height / 2;
        let bit = |x: u32, y: u32| buf[y as usize * pitch + x as usize / 8] >> (7 - x % 8) & 1 == 1;
        let px = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| match (bit(x, y), bit(x, y + h)) {
            (false, false) => 0xFF00_0000,
            (false, true) => 0xFFFF_FFFF,
            (true, false) => 0,
            (true, true) => 0xFF00_0000,
        });
        return (px.collect(), w, h);
    }
    let masked = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
    let mut px = Vec::with_capacity((w * info.Height) as usize);
    for row in buf.chunks_exact(pitch).take(info.Height as usize) {
        for p in row.chunks_exact(4).take(w as usize) {
            let (b, g, r, a) = (p[0] as u32, p[1] as u32, p[2] as u32, p[3] as u32);
            px.push(if masked {
                // Mask 0: opaque colour. Mask 255: XOR, where black means "leave the screen alone".
                match (a, r | g | b) {
                    (0, _) => 0xFF00_0000 | r << 16 | g << 8 | b,
                    (_, 0) => 0,
                    _ => 0xFF00_0000,
                }
            } else {
                a << 24 | (r * a / 255) << 16 | (g * a / 255) << 8 | (b * a / 255)
            });
        }
    }
    (px, w, info.Height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_monochrome_pointers() {
        // One row of 8 pixels: black, white, transparent, inverted, then transparent.
        let and = 0b0011_1111u8;
        let xor = 0b0101_0000u8;
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO { Type: 1, Width: 8, Height: 2, Pitch: 1, ..Default::default() };
        let (px, w, h) = pixels(&[and, xor], &info);
        assert_eq!((w, h), (8, 1));
        assert_eq!(&px[..5], &[0xFF00_0000, 0xFFFF_FFFF, 0, 0xFF00_0000, 0]);
    }

    #[test]
    fn premultiplies_colour_pointers() {
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO { Type: 2, Width: 1, Height: 1, Pitch: 4, ..Default::default() };
        let (px, ..) = pixels(&[255, 0, 0, 128], &info);
        assert_eq!(px[0], 0x8000_0080);
    }

    /// Windows' own arrow and text cursor cover both kinds, with and without colour.
    #[test]
    fn reads_the_pointers_of_windows() {
        for id in [IDC_ARROW, IDC_IBEAM, IDC_HAND] {
            let ((px, w, h), tip) = unsafe { read(LoadCursorW(None, id).unwrap()) }.expect("a standard pointer is readable");
            assert_eq!(px.len(), (w * h) as usize);
            assert!((16..=256).contains(&w) && (16..=256).contains(&h), "{w}x{h}");
            assert!(tip.x < w as i32 && tip.y < h as i32);
            let seen = px.iter().filter(|p| **p >> 24 > 0).count();
            assert!(seen > 10 && seen < px.len() / 2, "{seen} of {} pixels are visible", px.len());
        }
    }

    #[test]
    fn the_pointer_moves_with_the_picture() {
        // A game window of 1000x500 at (200, 100) that is recorded at half its size.
        let from = RECT { left: 200, top: 100, right: 1200, bottom: 600 };
        let to = RECT { left: 0, top: 0, right: 500, bottom: 250 };
        let r = carry(POINT { x: 700, y: 300 }, (32, 32), from, to);
        assert_eq!((r.left, r.top, r.right, r.bottom), (250, 100, 266, 116));
        assert_eq!(carry(POINT { x: 5, y: 7 }, (32, 32), to, to), RECT { left: 5, top: 7, right: 37, bottom: 39 });
    }
}
