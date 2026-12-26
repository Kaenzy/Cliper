//! What the tests share: starting the stand-in, and reading what the hook delivered.

use cliper_game_hook::{Hook, Included, State};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::*;

/// The released DLL, which nearly all tests use.
pub fn dll() -> PathBuf {
    dlls().join("release/cliper_game_hook.dll")
}

/// The DLL that can measure itself and break on purpose.
pub fn test_dll() -> PathBuf {
    dlls().join("test/cliper_game_hook.dll")
}

fn dlls() -> PathBuf {
    std::env::var("CLIPER_HOOK_DLLS").expect("run the tests through testing/run.sh").into()
}

/// The stand-in as a person would have included it.
pub fn included() -> Included {
    Included { name: "Stand-in".into(), programs: vec!["cliper-standin.exe".into()], titles: vec!["Cliper test".into()], ..Default::default() }
}

/// The program of the stand-in.
pub fn standin() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors().map(|d| d.join("cliper-standin.exe")).find(|p| p.exists()).expect("the stand-in is not built")
}

/// A running stand-in. Ends with this value, whatever happens to the test.
pub struct Game {
    pub child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pub window: isize,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub fps: f64,
    pub worst_ms: f64,
    pub swap_us: f64,
    pub spoiled: u64,
    pub overlaid: u64,
    pub cpu_ms: f64,
}

impl Game {
    pub fn start(options: &str) -> Game {
        Self::start_as(&standin(), options, &[])
    }

    pub fn start_as(program: &Path, options: &str, env: &[(&str, &str)]) -> Game {
        const NO_WINDOW: u32 = 0x0800_0000;
        let mut child = Command::new(program)
            .args(options.split_whitespace())
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(NO_WINDOW)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let mut g = Game { input, output: BufReader::new(child.stdout.take().unwrap()), child, window: 0 };
        g.window = g.line().strip_prefix("window ").unwrap().parse().unwrap();
        g
    }

    pub fn send(&mut self, command: &str) {
        writeln!(self.input, "{command}").expect("the stand-in is gone");
    }

    pub fn line(&mut self) -> String {
        let mut s = String::new();
        self.output.read_line(&mut s).unwrap();
        assert!(!s.is_empty(), "the stand-in ended: {:?}", self.child.wait());
        s.trim().to_string()
    }

    /// Since the last time this was asked.
    pub fn stats(&mut self) -> Stats {
        self.send("stats");
        let line = self.line();
        let value = |k: &str| -> f64 {
            line.split(' ').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).unwrap().parse().unwrap()
        };
        Stats { fps: value("fps"), worst_ms: value("worst_ms"), swap_us: value("swap_us"), spoiled: value("spoiled") as u64, overlaid: value("overlaid") as u64, cpu_ms: value("cpu_ms") }
    }

    /// Average time in nanoseconds that the hook takes for a swap whose picture is not needed.
    pub fn measure(&mut self, calls: u32) -> f64 {
        self.send(&format!("measure {calls}"));
        self.line().strip_prefix("measured ").unwrap().parse().unwrap()
    }

    pub fn alive(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    /// Ends it the normal way and tells whether it ended without a crash.
    pub fn quit(mut self) -> bool {
        self.send("quit");
        self.line() == "bye" && self.child.wait().unwrap().success()
    }

    pub fn memory(&self) -> usize {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::System::ProcessStatus::*;
        let mut m = PROCESS_MEMORY_COUNTERS::default();
        unsafe { GetProcessMemoryInfo(windows::Win32::Foundation::HANDLE(self.child.as_raw_handle()), &mut m, size_of_val(&m) as u32).unwrap() };
        m.PagefileUsage
    }

    pub fn handles(&self) -> u32 {
        use std::os::windows::io::AsRawHandle;
        let mut n = 0;
        unsafe { windows::Win32::System::Threading::GetProcessHandleCount(windows::Win32::Foundation::HANDLE(self.child.as_raw_handle()), &mut n).unwrap() };
        n
    }

    /// Whether our DLL is loaded in the stand-in.
    pub fn has_dll(&self) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::System::ProcessStatus::*;
        let process = windows::Win32::Foundation::HANDLE(self.child.as_raw_handle());
        let (mut list, mut need) = ([HMODULE::default(); 512], 0);
        unsafe {
            K32EnumProcessModules(process, list.as_mut_ptr(), size_of_val(&list) as u32, &mut need).unwrap();
            list[..need as usize / size_of::<HMODULE>()].iter().any(|m| {
                let mut name = [0; 260];
                let n = K32GetModuleBaseNameW(process, Some(*m), &mut name);
                String::from_utf16_lossy(&name[..n as usize]).eq_ignore_ascii_case("cliper_game_hook.dll")
            })
        }
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A Direct3D device like the one of the recorder.
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    staging: Option<ID3D11Texture2D>,
    own: Option<ID3D11Texture2D>,
}

pub fn gpu(luid: u64) -> Gpu {
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(LUID { LowPart: luid as u32, HighPart: (luid >> 32) as i32 }).unwrap();
        let (mut device, mut context) = (None, None);
        let level = [D3D_FEATURE_LEVEL_11_0];
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), flags, Some(&level), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).unwrap();
        Gpu { device: device.unwrap(), context: context.unwrap(), staging: None, own: None }
    }
}

impl Gpu {
    /// Copies a picture like a recorder does, without waiting for anything.
    pub fn copy(&mut self, t: &ID3D11Texture2D) {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            d.MiscFlags = 0;
            if self.own.is_none() {
                self.device.CreateTexture2D(&d, None, Some(&mut self.own)).unwrap();
            }
            self.context.CopyResource(self.own.as_ref().unwrap(), t);
            self.context.Flush();
        }
    }
}

/// A picture in normal memory, top row first.
pub struct Pixels {
    pub width: usize,
    pub height: usize,
    data: Vec<[u8; 4]>,
}

impl Gpu {
    pub fn read(&mut self, t: &ID3D11Texture2D) -> Pixels {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            t.GetDesc(&mut d);
            let mut have = D3D11_TEXTURE2D_DESC::default();
            if let Some(s) = &self.staging {
                s.GetDesc(&mut have);
            }
            if (have.Width, have.Height) != (d.Width, d.Height) {
                let s = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, MiscFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, ..d };
                self.staging = None;
                self.device.CreateTexture2D(&s, None, Some(&mut self.staging)).unwrap();
            }
            let s = self.staging.as_ref().unwrap();
            self.context.CopyResource(s, t);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(s, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
            let (width, height) = (d.Width as usize, d.Height as usize);
            let mut data = Vec::with_capacity(width * height);
            for y in 0..height {
                data.extend_from_slice(std::slice::from_raw_parts(m.pData.cast::<u8>().add(y * m.RowPitch as usize).cast(), width));
            }
            self.context.Unmap(s, 0);
            Pixels { width, height, data }
        }
    }
}

impl Pixels {
    /// Red, green, blue.
    pub fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let [b, g, r, _] = self.data[y * self.width + x];
        [r, g, b]
    }

    /// Checks every row and returns the number the stand-in drew. An error names what is wrong.
    pub fn number(&self) -> Result<u32, String> {
        let (w, h) = (self.width, self.height);
        let near = |x: usize, y: usize, want: [u8; 3]| match self.at(x, y).iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1) {
            true => Ok(()),
            false => Err(format!("pixel {x},{y} is {:?} instead of {want:?}", self.at(x, y))),
        };
        for (x, y, want) in [(12, 12, [255, 0, 0]), (w - 12, 12, [0, 255, 0]), (12, h - 12, [0, 0, 255]), (w - 12, h - 12, [255, 255, 0])] {
            near(x, y, want)?;
        }
        for x in (0..w).step_by(7).chain([w - 1]) {
            near(x, 0, [255, 0, 255])?;
            near(x, h - 1, [255, 0, 255])?;
        }
        for x in (30..w - 30).step_by(11) {
            let part = |f: f64| (f * 255.0).round() as u8;
            near(x, h - 12, [part(x as f64 / w as f64), 128, part(1.0 - x as f64 / w as f64)])?;
        }
        let mut found = None;
        for y in 1..h - 25 {
            near(0, y, [255, 0, 255])?;
            near(w - 1, y, [255, 0, 255])?;
            if y < 24 {
                continue;
            }
            let mut n = 0;
            for bit in 0..16 {
                let x = (bit * 2 + 1) * w / 32;
                let on = self.at(x, y)[0] > 127;
                near(x, y, [on as u8 * 255; 3])?;
                n |= (on as u32) << bit;
            }
            if *found.get_or_insert(n) != n {
                return Err(format!("row {y} belongs to picture {n}, the rows above to {}", found.unwrap()));
            }
        }
        Ok(found.unwrap())
    }
}

/// Waits until the state is no longer `Starting`, asking for pictures like a recorder.
pub fn settle(hook: &mut Hook, patience: u64) -> State {
    let end = Instant::now() + Duration::from_secs(patience);
    loop {
        let s = hook.state();
        if s != State::Starting || Instant::now() > end {
            return s;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Calls `f` evenly spaced, as the recorder does, and with the same priority as Cliper's own thread.
pub fn tick(fps: u32, secs: f64, mut f: impl FnMut()) {
    use windows::Win32::System::Threading::*;
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
    let start = Instant::now();
    for i in 1..=(secs * fps as f64) as u32 {
        let at = start + Duration::from_secs_f64(i as f64 / fps as f64);
        while Instant::now() + Duration::from_millis(1) < at {
            std::thread::sleep(Duration::from_millis(1));
        }
        while Instant::now() < at {
            std::hint::spin_loop();
        }
        f();
    }
}

