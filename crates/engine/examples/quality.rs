//! Measures picture quality: runs known frames through the real scaling and encoding path.
//!
//! ffmpeg -i game.y4m -f rawvideo -pix_fmt bgra - | quality <width> <height> <amd|nvidia|sw> <level|H:FPS:MEAN:PEAK> out.mp4

use cliper_engine::capture::Image;
use cliper_engine::convert::{output_size, Converter};
use cliper_engine::encoder::{Packet, Settings, VideoEncoder};
use cliper_engine::engine::LEVELS;
use cliper_engine::gpu::{adapters, Gpu};
use cliper_engine::ring::{Ring, StreamConfig};
use cliper_engine::{clock::SECOND, mp4, ComGuard, Result};
use std::io::Read;
use std::sync::Arc;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (w, h): (u32, u32) = (a[0].parse().unwrap(), a[1].parse().unwrap());
    let _com = ComGuard::new()?;
    let software = a[2] == "sw";
    let all = adapters()?;
    let pick = all.iter().find(|x| x.name.to_lowercase().contains(&a[2])).unwrap_or(&all[0]);
    let gpu = Gpu::new(pick)?;
    let (height, fps, mean, peak) = match LEVELS.iter().find(|l| l.id == a[3]) {
        Some(l) => (l.height, l.fps, l.mean, l.peak),
        None => {
            let p: Vec<u32> = a[3].split(':').map(|v| v.parse().unwrap()).collect();
            (p[0], p[1], p[2], p[3])
        }
    };
    let (ow, oh) = output_size((w, h), height);
    let mut enc = VideoEncoder::open(&gpu, Settings { width: ow, height: oh, fps, mean, peak }, software, &[])?;
    let mut conv = Converter::new(&gpu, (ow, oh), fps)?;
    let tex = gpu.texture(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32)?;
    let mut ring = Ring::new(3600 * SECOND, usize::MAX);
    let mut config: Option<Arc<StreamConfig>> = None;
    let mut count = 0u32;
    let mut store = |sps: &[u8], pps: &[u8], p: Packet| {
        let c = config.get_or_insert_with(|| {
            Arc::new(StreamConfig { width: ow, height: oh, fps, sps: sps.to_vec(), pps: pps.to_vec(), audio: vec![] })
        });
        ring.push_video(c, p.data, p.pts, p.key);
        count += 1;
    };
    let mut frame = vec![0u8; (w * h * 4) as usize];
    let area = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
    let mut n = 0i64;
    let paced = std::env::var("CLIPER_PACED").is_ok();
    let mut meter = cliper_engine::sysinfo::GpuMeter::new(std::process::id());
    let began = std::time::Instant::now();
    while std::io::stdin().read_exact(&mut frame).is_ok() {
        unsafe { gpu.ctx.UpdateSubresource(&tex, 0, None, frame.as_ptr().cast(), w * 4, 0) };
        let f = loop {
            enc.poll(&mut store)?;
            if let Some(f) = enc.frame()? {
                break f;
            }
            std::thread::sleep(std::time::Duration::from_micros(300));
        };
        if paced {
            let due = std::time::Duration::from_micros(n as u64 * 1_000_000 / fps as u64);
            std::thread::sleep(due.saturating_sub(began.elapsed()));
        }
        conv.run(&Image { texture: &tex, area, pointer: None, moved: true }, &f.texture, f.slice)?;
        enc.submit(&f, n * SECOND / fps as i64, n % fps as i64 == 0, &mut store)?;
        n += 1;
    }
    if let (true, Some(m)) = (paced, meter.as_mut()) {
        let (render, video) = m.read();
        print!("gpu 3d {render:.1}% video {video:.1}% | ");
    }
    for _ in 0..200 {
        enc.poll(&mut store)?;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let name = enc.name.clone();
    let w = mp4::write_clip(std::path::Path::new(&a[4]), &ring.snapshot(0), i64::MAX)?;
    println!("{name}: {n} frames in, {count} out, {:.1} Mbps", w.bytes as f64 * 8.0 / w.seconds / 1e6);
    Ok(())
}
