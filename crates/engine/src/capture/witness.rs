//! A second route that only looks at the game, next to the one in use. It never waits for a picture,
//! and hands every one back at once.

use super::{size_of_rect, Duplication, Grab, Screen, Source};
use crate::gpu::{Gpu, Monitor};
use crate::route::Route;
use crate::{Context, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

pub struct Witness {
    eye: Eye,
    points: Points,
}

enum Eye {
    Duplication(Duplication),
    Screen(Screen),
}

impl Witness {
    pub fn open(route: Route, gpu: &Gpu, monitor: &Monitor, area: Option<RECT>, fps: u32) -> Result<Witness> {
        let eye = match route {
            Route::Duplication => Eye::Duplication(Duplication { patience: 0, ..Duplication::new(gpu, monitor, area, fps)? }),
            _ => Eye::Screen(Screen::new(gpu, monitor, area, fps)?),
        };
        Ok(Witness { eye, points: Points::new(gpu)? })
    }

    /// Whether the game moved since the last look. `None` if there is nothing new at all.
    pub fn look(&mut self) -> Result<Option<bool>> {
        match &mut self.eye {
            Eye::Duplication(d) => {
                let seen = match d.grab()? {
                    Grab::New(i) => {
                        if i.moved {
                            self.points.take(i.texture, i.area);
                        }
                        Some(i.moved)
                    }
                    Grab::Same => None,
                };
                d.release()?;
                Ok(seen)
            }
            Eye::Screen(s) => {
                let new = s.frames.take()?;
                if let Some(t) = s.frames.newest().filter(|_| new) {
                    self.points.take(t, s.area);
                }
                s.frames.held.clear();
                Ok(new.then_some(true))
            }
        }
    }

    /// Whether `other` is nearly one colour, and what this route saw last is not. This waits for
    /// the graphics chip.
    pub fn sees_more(&self, gpu: &Gpu, other: &ID3D11Texture2D, area: RECT) -> Result<bool> {
        let mut points = Points::new(gpu)?;
        points.take(other, area);
        Ok(!self.points.are_plain()? && points.are_plain()?)
    }
}

/// A few pixels spread over a picture.
struct Points {
    copy: ID3D11Texture2D,
    ctx: ID3D11DeviceContext,
    taken: bool,
}

impl Points {
    /// So many rows, with so many pixels each.
    const N: u32 = 8;

    fn new(gpu: &Gpu) -> Result<Points> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: Self::N,
            Height: Self::N,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut copy = None;
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut copy)).ctx("creating a texture")? };
        Ok(Points { copy: copy.unwrap(), ctx: gpu.ctx.clone(), taken: false })
    }

    fn take(&mut self, picture: &ID3D11Texture2D, area: RECT) {
        let (w, h) = size_of_rect(area);
        for (y, x) in (0..Self::N).flat_map(|y| (0..Self::N).map(move |x| (y, x))) {
            let at = |from: i32, long: u32, i: u32| from as u32 + long * (2 * i + 1) / (2 * Self::N);
            let (left, top) = (at(area.left, w, x), at(area.top, h, y));
            let pixel = D3D11_BOX { left, top, front: 0, right: left + 1, bottom: top + 1, back: 1 };
            unsafe { self.ctx.CopySubresourceRegion(&self.copy, 0, x, y, 0, picture, 0, Some(&pixel)) };
        }
        self.taken = true;
    }

    fn are_plain(&self) -> Result<bool> {
        if !self.taken {
            return Ok(true);
        }
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        let mut pixels = Vec::new();
        unsafe {
            self.ctx.Map(&self.copy, 0, D3D11_MAP_READ, 0, Some(&mut m)).ctx("looking at the picture")?;
            for y in 0..Self::N as usize {
                pixels.extend_from_slice(std::slice::from_raw_parts(m.pData.cast::<[u8; 4]>().byte_add(y * m.RowPitch as usize), Self::N as usize));
            }
            self.ctx.Unmap(&self.copy, 0);
        }
        Ok(plain(&pixels))
    }
}

/// Whether nearly all pixels have the same colour. Up to a quarter may differ, because a message
/// or the volume display may lie on top of a black picture.
fn plain(pixels: &[[u8; 4]]) -> bool {
    let differ = |a: &[u8; 4], b: &[u8; 4]| (0..3).any(|i| a[i].abs_diff(b[i]) > 24);
    pixels.iter().any(|p| pixels.iter().filter(|q| differ(p, q)).count() * 4 <= pixels.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_an_empty_picture_from_a_dark_one() {
        let picture = |f: fn(usize) -> u8| (0..64).map(|i| [f(i), f(i), f(i), 255]).collect::<Vec<_>>();
        assert!(plain(&picture(|_| 0)));
        assert!(plain(&picture(|i| (i % 16) as u8)), "a little noise in the dark");
        assert!(plain(&picture(|i| if i < 16 { 255 } else { 0 })), "a message on a black screen");
        assert!(!plain(&picture(|i| if i < 20 { 255 } else { 0 })));
        assert!(!plain(&picture(|i| i as u8 * 4)));
    }
}
