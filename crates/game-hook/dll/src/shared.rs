//! The Direct3D side: a small device of our own on the game's graphics chip, and the textures the
//! recorder can open. Made by the worker, because it takes a while.

use cliper_hook_link::{Reason, SLOTS};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use windows::core::Interface;
use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;

/// How OpenGL describes the chip it draws with.
#[derive(Clone, PartialEq)]
pub struct Chip {
    pub luid: Option<u64>,
    pub name: String,
}

#[derive(Clone)]
pub struct Device {
    pub raw: ID3D11Device,
    pub context: ID3D11DeviceContext4,
    /// Counts up as the chip finishes pictures.
    pub fence: ID3D11Fence,
    /// The last number given to a picture. Numbers never repeat, or a new picture could pass for
    /// finished because of an old one.
    pub issued: Arc<AtomicU64>,
    pub luid: u64,
    chip: Chip,
}

/// Everything needed for pictures of one size.
pub struct Textures {
    pub device: Device,
    pub size: (u32, u32),
    pub list: [ID3D11Texture2D; SLOTS],
    pub handles: [u64; SLOTS],
}

// Direct3D objects may be used from any thread. Only the drawing thread uses the context.
unsafe impl Send for Device {}
unsafe impl Send for Textures {}

impl Device {
    pub fn fits(&self, chip: &Chip) -> bool {
        self.chip == *chip
    }

    pub fn new(chip: Chip) -> Result<Device, Reason> {
        let adapter = find(&chip).ok_or(Reason::UnknownChip)?;
        let make = || unsafe {
            let (mut raw, mut context) = (None, None);
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut raw),
                None,
                Some(&mut context),
            )?;
            let (raw, context): (ID3D11Device, ID3D11DeviceContext) = (raw.unwrap(), context.unwrap());
            let mut fence = None;
            raw.cast::<ID3D11Device5>()?.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)?;
            Ok(Device { raw, context: context.cast()?, fence: fence.unwrap(), issued: Arc::default(), luid: number(adapter.GetDesc1()?.AdapterLuid), chip: chip.clone() })
        };
        make().map_err(|_: windows::core::Error| Reason::NoDevice)
    }

    pub fn textures(&self, size: (u32, u32)) -> Result<Textures, Reason> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
        };
        let make = || unsafe {
            let (mut list, mut handles) = (Vec::with_capacity(SLOTS), [0; SLOTS]);
            for handle in &mut handles {
                let mut t = None;
                self.raw.CreateTexture2D(&desc, None, Some(&mut t))?;
                let t: ID3D11Texture2D = t.unwrap();
                *handle = t.cast::<IDXGIResource>()?.GetSharedHandle()?.0 as u64;
                list.push(t);
            }
            Ok((list, handles))
        };
        let (list, handles) = make().map_err(|_: windows::core::Error| Reason::NoDevice)?;
        let list = list.try_into().map_err(|_| Reason::NoDevice)?;
        Ok(Textures { device: self.clone(), size, list, handles })
    }
}

fn number(luid: LUID) -> u64 {
    (luid.HighPart as u32 as u64) << 32 | luid.LowPart as u64
}

/// The chip OpenGL draws with. Sharing between two different ones is impossible, so without the exact
/// number the name has to fit exactly one.
fn find(chip: &Chip) -> Option<IDXGIAdapter1> {
    let mut found: Option<(IDXGIAdapter1, u64)> = None;
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(d) = adapter.GetDesc1() else { continue };
            let end = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
            let name = String::from_utf16_lossy(&d.Description[..end]);
            let luid = number(d.AdapterLuid);
            let fits = match chip.luid {
                Some(l) => l == luid,
                None => d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 && !name.is_empty() && chip.name.contains(name.trim()),
            };
            match &found {
                // Some laptops list the same chip twice.
                Some((_, l)) if fits && *l != luid => return None,
                None if fits => found = Some((adapter, luid)),
                _ => {}
            }
        }
    }
    found.map(|(a, _)| a)
}
