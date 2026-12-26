//! A stand-in for a game: a picture that keeps a graphics chip fully busy, drawn without any frame
//! limit like current games do. The check plays it in a window nobody can see, the speed test on
//! the whole screen.

use crate::gpu::{self, Adapter, Gpu, Monitor};
use crate::{ComGuard, Context, Error, Result};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

/// About what a light game reaches on an older laptop.
const TARGET_FPS: f64 = 200.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct Score {
    pub fps: f64,
    /// Only one frame in a hundred took longer than this, in milliseconds.
    pub slowest: f64,
}

pub struct StandIn {
    window: Window,
    gpu: Gpu,
    chain: IDXGISwapChain1,
    view: ID3D11RenderTargetView,
    constants: ID3D11Buffer,
    frame: u32,
    work: u32,
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

impl Window {
    /// Covers a screen, either for everybody to see or cloaked: Windows then treats the window like
    /// any other but does not show it.
    fn open(monitor: &Monitor, visible: bool) -> Result<Window> {
        unsafe extern "system" fn on_message(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            match m {
                WM_KEYDOWN | WM_LBUTTONDOWN | WM_CLOSE => PostQuitMessage(0),
                WM_SETCURSOR => {
                    SetCursor(None);
                }
                _ => return DefWindowProcW(h, m, w, l),
            }
            LRESULT(0)
        }
        let (r, size) = (monitor.rect, monitor.size());
        unsafe {
            let module = GetModuleHandleW(None)?;
            let class = WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: module.into(), lpszClassName: w!("CliperStandIn"), ..Default::default() };
            RegisterClassW(&class);
            let ex = if visible { WS_EX_TOPMOST } else { WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE };
            let h = CreateWindowExW(ex, class.lpszClassName, w!("Cliper speed test"), WS_POPUP, r.left, r.top, size.0 as i32, size.1 as i32, None, None, Some(module.into()), None)?;
            let window = Window(h);
            if visible {
                let _ = ShowWindow(h, SW_SHOW);
                let _ = SetForegroundWindow(h);
            } else {
                let hidden = BOOL::from(true);
                DwmSetWindowAttribute(h, DWMWA_CLOAK, (&raw const hidden).cast(), 4).ctx("hiding the test")?;
                SetWindowPos(h, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
            }
            Ok(window)
        }
    }
}

impl StandIn {
    /// Starts a game on a chip and finds the amount of work that keeps the chip fully busy at the
    /// usual frame rate. `None` if the user stopped it. A window keeps the first chip that drew
    /// into it, so every stand-in has its own.
    pub fn start(chip: &Adapter, monitor: &Monitor, visible: bool) -> Result<Option<StandIn>> {
        let window = Window::open(monitor, visible)?;
        let (width, height) = monitor.size();
        let gpu = Gpu::new(chip)?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
            ..Default::default()
        };
        let cb = D3D11_BUFFER_DESC { ByteWidth: 16, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
        let port = D3D11_VIEWPORT { Width: width as f32, Height: height as f32, MaxDepth: 1.0, ..Default::default() };
        let mut game = unsafe {
            let factory: IDXGIFactory2 = chip.raw.GetParent()?;
            let chain = factory.CreateSwapChainForHwnd(&gpu.device, window.0, &desc, None, None).ctx("starting the test")?;
            let back: ID3D11Texture2D = chain.GetBuffer(0)?;
            let (mut view, mut vs, mut ps, mut constants) = (None, None, None, None);
            gpu.device.CreateRenderTargetView(&back, None, Some(&mut view))?;
            gpu.device.CreateVertexShader(include_bytes!("shaders/standin_vs.cso"), None, Some(&mut vs))?;
            gpu.device.CreatePixelShader(include_bytes!("shaders/standin_ps.cso"), None, Some(&mut ps))?;
            gpu.device.CreateBuffer(&cb, None, Some(&mut constants))?;
            gpu.ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            gpu.ctx.VSSetShader(vs.as_ref(), None);
            gpu.ctx.PSSetShader(ps.as_ref(), None);
            gpu.ctx.PSSetConstantBuffers(0, Some(&[constants.clone()]));
            gpu.ctx.RSSetViewports(Some(&[port]));
            StandIn { window, gpu, chain, view: view.unwrap(), constants: constants.unwrap(), frame: 0, work: 8 }
        };
        for _ in 0..5 {
            let Some(s) = game.play(Duration::from_millis(400))? else { return Ok(None) };
            game.work = (game.work as f64 * (s.fps / TARGET_FPS).clamp(0.2, 6.0)).round().clamp(1.0, 4000.0) as u32;
        }
        Ok(Some(game))
    }

    pub fn window(&self) -> isize {
        self.window.0 .0 as isize
    }

    fn draw(&mut self) -> Result<()> {
        self.frame += 1;
        let data = [self.frame, self.work, 0, 0];
        let ctx = &self.gpu.ctx;
        unsafe {
            ctx.UpdateSubresource(&self.constants, 0, None, data.as_ptr().cast(), 0, 0);
            ctx.OMSetRenderTargets(Some(&[Some(self.view.clone())]), None);
            ctx.Draw(3, 0);
            self.chain.Present(0, DXGI_PRESENT_ALLOW_TEARING).ok()?;
        }
        Ok(())
    }

    /// Plays for a while. `None` if the user pressed a key.
    pub fn play(&mut self, time: Duration) -> Result<Option<Score>> {
        let mut times = Vec::new();
        let start = Instant::now();
        let mut last = start;
        while start.elapsed() < time {
            let mut m = MSG::default();
            while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                if m.message == WM_QUIT {
                    return Ok(None);
                }
                unsafe { DispatchMessageW(&m) };
            }
            self.draw()?;
            let now = Instant::now();
            times.push((now - last).as_secs_f64() * 1000.0);
            last = now;
        }
        let fps = times.len() as f64 / start.elapsed().as_secs_f64();
        times.sort_by(f64::total_cmp);
        Ok(Some(Score { fps, slowest: times[times.len() * 99 / 100] }))
    }
}

// ---------------------------------------------------------------------------------------------
// In a process of its own

const WORD: &str = "--stand-in";

/// A hidden stand-in in another process, where real games are too. Within one process it would get
/// in the recorder's way, and the recorder would seem to skip pictures.
pub struct Guest {
    child: Child,
    input: ChildStdin,
    answers: Receiver<String>,
    window: isize,
}

impl Guest {
    pub fn start(chip: &Adapter, monitor: &Monitor) -> Result<Guest> {
        let mut child = Command::new(std::env::current_exe()?)
            .args([WORD, &format!("{}:{}", chip.luid.HighPart, chip.luid.LowPart), &monitor.id])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000) // no console window
            .spawn()
            .ctx("starting the test")?;
        let (input, output) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        // Read on a thread of its own, so that a hanging graphics driver cannot hold up the check.
        let (tx, answers) = channel();
        std::thread::spawn(move || output.lines().map_while(std::io::Result::ok).all(|line| tx.send(line).is_ok()));
        let mut guest = Guest { child, input, answers, window: 0 };
        guest.window = guest.answer(Duration::from_secs(20))?[0] as isize;
        Ok(guest)
    }

    pub fn window(&self) -> isize {
        self.window
    }

    /// Plays for a while and says how it went.
    pub fn play(&mut self, time: Duration) -> Result<Score> {
        writeln!(self.input, "{}", time.as_millis())?;
        let a = self.answer(time + Duration::from_secs(10))?;
        Ok(Score { fps: a[0], slowest: a[1] })
    }

    fn answer(&mut self, limit: Duration) -> Result<[f64; 2]> {
        let line = self.answers.recv_timeout(limit).map_err(|e| {
            Error::new(if e == RecvTimeoutError::Timeout { "The test took too long" } else { "The test ended early" })
        })?;
        let mut n = line.split_whitespace().map(str::parse);
        match (n.next(), n.next()) {
            (Some(Ok(a)), Some(Ok(b))) => Ok([a, b]),
            _ => Err(Error::new(line.trim())),
        }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The other side of `Guest`. A program that uses one calls this before anything else and leaves
/// if the answer is true.
pub fn was_guest() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [word, chip, screen] = &args[..] else { return false };
    if word != WORD {
        return false;
    }
    if let Err(e) = serve(chip, screen) {
        println!("{e}");
    }
    true
}

fn serve(chip: &str, screen: &str) -> Result<()> {
    crate::sysinfo::use_real_pixels();
    let _com = ComGuard::new()?;
    let gone = || Error::new("The screens changed during the test");
    let chip = gpu::adapters()?.into_iter().find(|a| format!("{}:{}", a.luid.HighPart, a.luid.LowPart) == chip).ok_or_else(gone)?;
    let screen = gpu::monitors()?.into_iter().find(|m| m.id == screen).ok_or_else(gone)?;
    let Some(mut game) = StandIn::start(&chip, &screen, false)? else { return Ok(()) };
    println!("{} 0", game.window());
    // Ends when the other side closes its end.
    for line in std::io::stdin().lines() {
        let time = Duration::from_millis(line?.trim().parse().unwrap_or(0));
        let Some(s) = game.play(time)? else { break };
        println!("{} {}", s.fps, s.slowest);
    }
    Ok(())
}
