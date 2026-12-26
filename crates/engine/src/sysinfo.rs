//! Facts about this PC for the check report, and the app's own resource use.

use crate::gpu::{same_luid, wide};
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, LUID};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::*;
use windows::Win32::System::IO::DeviceIoControl;

fn registry(path: PCWSTR, name: PCWSTR) -> String {
    let mut buf = [0u16; 256];
    let mut n = size_of_val(&buf) as u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, path, name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut n)) };
    if r.is_ok() { wide(&buf).trim().to_string() } else { String::new() }
}

/// For example 19045 on Windows 10 22H2.
pub fn windows_build() -> u32 {
    registry(w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuildNumber")).parse().unwrap_or(0)
}

pub fn windows_version() -> String {
    let key = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let build = windows_build();
    // The registry still says "Windows 10" on Windows 11.
    let mut name = registry(key, w!("ProductName"));
    if build >= 22000 {
        name = name.replace("Windows 10", "Windows 11");
    }
    format!("{name} {} (build {build})", registry(key, w!("DisplayVersion")))
}

pub fn cpu_name() -> String {
    registry(w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"), w!("ProcessorNameString"))
}

/// Logical processors this process may use.
pub fn cores() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
}

/// (total, free) physical memory in bytes.
pub fn memory() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut m) };
    (m.ullTotalPhys, m.ullAvailPhys)
}

/// `Some(true)` for a spinning hard drive, `None` if Windows does not know.
pub fn is_hard_drive(letter: char) -> Option<bool> {
    unsafe {
        let path = HSTRING::from(format!("\\\\.\\{letter}:"));
        let h = CreateFileW(&path, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, Default::default(), None).ok()?;
        let q = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceSeekPenaltyProperty, QueryType: PropertyStandardQuery, ..Default::default() };
        let mut d = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
        let mut n = 0;
        let r = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const q).cast()),
            size_of_val(&q) as u32,
            Some((&raw mut d).cast()),
            size_of_val(&d) as u32,
            Some(&mut n),
            None,
        );
        let _ = CloseHandle(h);
        r.ok().map(|_| d.IncursSeekPenalty)
    }
}

/// `None` on a desktop PC, otherwise whether the laptop runs on battery right now.
pub fn on_battery() -> Option<bool> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).ok()? };
    (s.BatteryFlag & 128 == 0 && s.BatteryFlag != 255).then_some(s.ACLineStatus == 0)
}

pub fn free_disk(path: &std::path::Path) -> Option<u64> {
    let mut free = 0;
    // The folder may not exist yet; its nearest existing parent is on the same drive.
    let dir = path.ancestors().find(|p| p.exists())?;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir.as_os_str()), Some(&mut free), None, None).ok()? };
    Some(free)
}

fn duration(t: FILETIME) -> Duration {
    Duration::from_nanos(((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) * 100)
}

/// Processor time this process has used so far.
pub fn cpu_time() -> Duration {
    let (mut a, mut b, mut kernel, mut user) = Default::default();
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user) };
    duration(kernel) + duration(user)
}

/// Processor time of each running thread of this process, with its name.
pub fn thread_times() -> Vec<(String, Duration)> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return out };
        let mut e = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut more = Thread32First(snap, &mut e).is_ok();
        while more {
            if e.th32OwnerProcessID == GetCurrentProcessId() {
                if let Ok(h) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, e.th32ThreadID) {
                    let (mut a, mut b, mut kernel, mut user) = Default::default();
                    let _ = GetThreadTimes(h, &mut a, &mut b, &mut kernel, &mut user);
                    let name = GetThreadDescription(h).map(|p| p.to_string().unwrap_or_default()).unwrap_or_default();
                    out.push((if name.is_empty() { "driver or Windows".into() } else { name }, duration(kernel) + duration(user)));
                    let _ = CloseHandle(h);
                }
            }
            more = Thread32Next(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

pub fn private_bytes() -> usize {
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), c.cb) };
    c.PrivateUsage
}

/// The process id of a running program.
pub fn process_named(exe: &str) -> Option<u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let (mut more, mut found) = (Process32FirstW(snap, &mut e).is_ok(), None);
        while more && found.is_none() {
            found = wide(&e.szExeFile).eq_ignore_ascii_case(exe).then_some(e.th32ProcessID);
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// Restricts this process to its first `n` cores, to imitate a slower PC.
pub fn limit_cores(n: u32) {
    let _ = unsafe { SetProcessAffinityMask(GetCurrentProcess(), (1usize << n) - 1) };
}

/// Measures how busy one process keeps each part of the graphics chip, using Windows' counters.
pub struct GpuMeter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

// The handles are not tied to a thread.
unsafe impl Send for GpuMeter {}

impl GpuMeter {
    pub fn new(pid: u32) -> Option<GpuMeter> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(None, 0, &mut query) != 0 {
                return None;
            }
            let path = HSTRING::from(format!("\\GPU Engine(pid_{pid}_*)\\Utilization Percentage"));
            let mut m = GpuMeter { query, counter: PDH_HCOUNTER::default() };
            if PdhAddEnglishCounterW(query, &path, 0, &mut m.counter) != 0 {
                return None;
            }
            PdhCollectQueryData(query);
            Some(m)
        }
    }

    /// (3D, video) load in percent since the last call.
    pub fn read(&mut self) -> (f64, f64) {
        self.chips().iter().fold((0.0, 0.0), |sum, (_, render, video)| (sum.0 + render, sum.1 + video))
    }

    /// The same for each graphics chip.
    pub fn chips(&mut self) -> Vec<(LUID, f64, f64)> {
        let mut out: Vec<(LUID, f64, f64)> = Vec::new();
        unsafe {
            PdhCollectQueryData(self.query);
            let (mut bytes, mut n) = (0, 0);
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut bytes, &mut n, None);
            let mut buf = vec![0u64; bytes as usize / 8 + 1];
            let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            if bytes == 0 || PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut bytes, &mut n, Some(items)) != 0 {
                return out;
            }
            for i in 0..n as usize {
                let item = &*items.add(i);
                let name = item.szName.to_string().unwrap_or_default();
                let Some(chip) = chip_of(&name) else { continue };
                let v = item.FmtValue.Anonymous.doubleValue;
                let at = out.iter().position(|c| same_luid(c.0, chip)).unwrap_or_else(|| {
                    out.push((chip, 0.0, 0.0));
                    out.len() - 1
                });
                if name.contains("engtype_3D") || name.contains("engtype_Compute") {
                    out[at].1 += v;
                } else if name.contains("engtype_Video") {
                    out[at].2 += v;
                }
            }
        }
        out
    }
}

/// Reads the chip from a name like `pid_4_luid_0x00000000_0x0000C8E1_phys_0_eng_3_engtype_3D`.
fn chip_of(name: &str) -> Option<LUID> {
    let mut parts = name.split("luid_").nth(1)?.split('_').map(|p| u32::from_str_radix(p.trim_start_matches("0x"), 16));
    let (high, low) = (parts.next()?.ok()?, parts.next()?.ok()?);
    Some(LUID { HighPart: high as i32, LowPart: low })
}

impl Drop for GpuMeter {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// Makes Windows report real pixels instead of scaled ones. The app gets this from its manifest.
pub fn use_real_pixels() {
    use windows::Win32::UI::HiDpi::*;
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// The same for the calling thread, whatever program it is part of.
pub fn use_real_pixels_here() {
    use windows::Win32::UI::HiDpi::*;
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_chip_from_a_counter_name() {
        let chip = chip_of("pid_18432_luid_0x00000001_0x0000C8E1_phys_0_eng_3_engtype_3D").unwrap();
        assert_eq!((chip.HighPart, chip.LowPart), (1, 0xC8E1));
        assert!(chip_of("something else").is_none());
    }
}
