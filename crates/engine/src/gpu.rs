//! Graphics adapters, monitors and the Direct3D device used for one capture session.

use crate::{Context, Error, Result};
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Foundation::{HMODULE, LUID, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS, HMONITOR};
use windows::Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager};

#[derive(Clone)]
pub struct Adapter {
    pub raw: IDXGIAdapter1,
    pub name: String,
    pub luid: LUID,
    pub vendor: u32,
    pub video_memory: usize,
}

#[derive(Clone)]
pub struct Monitor {
    pub adapter: Adapter,
    pub output: IDXGIOutput1,
    pub handle: HMONITOR,
    /// Windows device name such as `\\.\DISPLAY1`. Stable enough to remember a choice.
    pub id: String,
    pub rect: RECT,
    pub hz: u32,
    mode: Mode,
    pub rotated: bool,
    pub primary: bool,
}

/// Position, size and refresh rate.
type Mode = (i32, i32, u32, u32, u32);

impl Monitor {
    pub fn size(&self) -> (u32, u32) {
        ((self.rect.right - self.rect.left) as u32, (self.rect.bottom - self.rect.top) as u32)
    }

    /// Whether the screen has another resolution, refresh rate or place by now.
    pub fn changed(&self) -> bool {
        mode_of(&self.id) != self.mode
    }
}

fn mode_of(screen: &str) -> Mode {
    let mut m = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe {
        let _ = EnumDisplaySettingsW(&HSTRING::from(screen), ENUM_CURRENT_SETTINGS, &mut m);
        let at = m.Anonymous1.Anonymous2.dmPosition;
        (at.x, at.y, m.dmPelsWidth, m.dmPelsHeight, m.dmDisplayFrequency)
    }
}

pub fn wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}

/// Hardware adapters, in the order Windows prefers them.
pub fn adapters() -> Result<Vec<Adapter>> {
    let mut out: Vec<Adapter> = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ctx("starting graphics")?;
        for i in 0.. {
            let Ok(raw) = factory.EnumAdapters1(i) else { break };
            let d = raw.GetDesc1()?;
            let software = d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
            // Some hybrid laptops list the same adapter twice.
            if software || out.iter().any(|a| same_luid(a.luid, d.AdapterLuid)) {
                continue;
            }
            out.push(Adapter {
                raw,
                name: wide(&d.Description),
                luid: d.AdapterLuid,
                vendor: d.VendorId,
                video_memory: d.DedicatedVideoMemory,
            });
        }
    }
    Ok(out)
}

/// Makes Windows run this program on the graphics chip the main screen is wired to.
///
/// Laptops with two chips can only capture the screen efficiently from that one, it is usually the
/// Intel or AMD chip the game does not use, and hardware encoders only start on the chip Windows
/// puts first for a program. Windows offers this per program under Settings > Display > Graphics;
/// this sets the same option. Call it before anything touches graphics.
pub fn follow_screen() {
    if let Some(chip) = screen_chip() {
        prefer(chip);
    }
}

/// The two kinds of chips, as Windows numbers them.
pub const POWER_SAVING: u32 = 1;
pub const FAST: u32 = 2;

/// Makes Windows put this kind of chip first for this program. Also only works before anything
/// touches graphics.
pub fn prefer(chip: u32) {
    use windows::Win32::System::Registry::*;
    let Ok(exe) = std::env::current_exe() else { return };
    let value: Vec<u16> = format!("GpuPreference={chip};").encode_utf16().chain([0]).collect();
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\DirectX\\UserGpuPreferences"),
            &HSTRING::from(exe.as_os_str()),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            size_of_val(&value[..]) as u32,
        );
    }
}

/// Which kind of chip this is. `None` if there is only one.
pub fn kind_of(luid: LUID) -> Option<u32> {
    let all = adapters().ok().filter(|a| a.len() > 1)?;
    let fast = all.iter().max_by_key(|a| a.video_memory)?;
    Some(if same_luid(fast.luid, luid) { FAST } else { POWER_SAVING })
}

/// Takes back what `prefer` set.
pub fn forget_screen() {
    use windows::Win32::System::Registry::*;
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\DirectX\\UserGpuPreferences"), &HSTRING::from(exe.as_os_str())) };
}

/// The kind of chip the main screen hangs on, `None` if there is nothing to choose. Must not use DXGI: that would fix the choice for this process.
fn screen_chip() -> Option<u32> {
    use windows::Win32::Devices::Display::*;
    unsafe {
        let (mut np, mut nm) = (0, 0);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).ok().ok()?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).ok().ok()?;
        let main = paths[..np as usize].iter().find(|p| {
            let mode = modes.get(p.sourceInfo.Anonymous.modeInfoIdx as usize);
            mode.is_some_and(|m| {
                let at = m.Anonymous.sourceMode.position;
                m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE && at.x == 0 && at.y == 0
            })
        })?;
        let mut name = DISPLAYCONFIG_ADAPTER_NAME::default();
        name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME;
        name.header.size = size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32;
        name.header.adapterId = main.sourceInfo.adapterId;
        if DisplayConfigGetDeviceInfo(&mut name.header) != 0 {
            return None;
        }
        chip_kind(&wide(&name.adapterDevicePath))
    }
}

/// Reads the maker from a device path such as `\\?\PCI#VEN_8086&DEV_591B...`.
fn chip_kind(path: &str) -> Option<u32> {
    let path = path.to_ascii_uppercase();
    if path.contains("VEN_8086") {
        Some(POWER_SAVING)
    } else if path.contains("VEN_10DE") {
        Some(FAST)
    } else {
        // AMD makes both kinds. Windows' own choice is the best guess there.
        None
    }
}

pub fn same_luid(a: LUID, b: LUID) -> bool {
    a.LowPart == b.LowPart && a.HighPart == b.HighPart
}

pub fn monitors() -> Result<Vec<Monitor>> {
    let mut out = Vec::new();
    for adapter in adapters()? {
        for i in 0.. {
            unsafe {
                let Ok(o) = adapter.raw.EnumOutputs(i) else { break };
                let d = o.GetDesc()?;
                if !d.AttachedToDesktop.as_bool() {
                    continue;
                }
                let id = wide(&d.DeviceName);
                let mode = mode_of(&id);
                out.push(Monitor {
                    adapter: adapter.clone(),
                    output: o.cast()?,
                    handle: d.Monitor,
                    rect: d.DesktopCoordinates,
                    hz: mode.4,
                    mode,
                    id,
                    rotated: d.Rotation != DXGI_MODE_ROTATION_IDENTITY && d.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED,
                    primary: d.DesktopCoordinates.left == 0 && d.DesktopCoordinates.top == 0,
                });
            }
        }
    }
    if out.is_empty() {
        return Err(Error::new("No active screen found"));
    }
    Ok(out)
}

/// The Direct3D device shared by capture, conversion and encoding.
#[derive(Clone)]
pub struct Gpu {
    pub adapter: Adapter,
    pub device: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub manager: IMFDXGIDeviceManager,
}

impl Gpu {
    pub fn new(adapter: &Adapter) -> Result<Gpu> {
        unsafe {
            let (mut device, mut ctx) = (None, None);
            D3D11CreateDevice(
                &adapter.raw,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
            .ctx("starting the graphics device")?;
            let (device, ctx): (ID3D11Device, ID3D11DeviceContext) = (device.unwrap(), ctx.unwrap());
            // Encoders use the device from their own threads.
            let _ = ctx.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&device, token)?;
            Ok(Gpu { adapter: adapter.clone(), device, ctx, manager })
        }
    }

    pub fn texture(&self, width: u32, height: u32, format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, bind: u32) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut t = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut t)).ctx("creating a texture")? };
        Ok(t.unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_the_chip_behind_the_screen() {
        assert_eq!(chip_kind(r"\\?\PCI#VEN_8086&DEV_591B&SUBSYS_11C81043#3&11583659&0&10#{5b45201d}"), Some(1));
        assert_eq!(chip_kind(r"\\?\PCI#VEN_10DE&DEV_1C20&SUBSYS_11C81043#4&1c3d25bb&0&0008#{5b45201d}"), Some(2));
        assert_eq!(chip_kind(r"\\?\PCI#VEN_1002&DEV_164E#4&2f8e&0&0041#{5b45201d}"), None);
    }
}
