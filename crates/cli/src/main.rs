//! A bare test program for the recording engine. The app does not use it.
//!
//! cliper-cli buffer [--monitor N] [--level light|balanced|high] [--secs 30] [--run 12]
//!                   [--out clip.mp4] [--record rec.mp4] [--mic] [--split PID] [--game-sound PID] [--software]
//!                   [--window HANDLE] [--route mirror|duplication|screen] [--busy] [--cores N] [--ram MB]
//!                   [--threads]

use cliper_engine::audio::{AudioSettings, MicChoice, Sound};
use cliper_engine::engine::{Config, Engine, Target, LEVELS};
use cliper_engine::route::Route;
use cliper_engine::{gpu, standin, sysinfo, Result};
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Args(Vec<String>);

impl Args {
    fn has(&self, k: &str) -> bool {
        self.0.iter().any(|a| a == k)
    }
    fn get(&self, k: &str) -> Option<&str> {
        let i = self.0.iter().position(|a| a == k)?;
        self.0.get(i + 1).map(String::as_str)
    }
    fn num(&self, k: &str, default: u32) -> u32 {
        self.get(k).and_then(|v| v.parse().ok()).unwrap_or(default)
    }
}

fn main() {
    if standin::was_guest() {
        return;
    }
    sysinfo::use_real_pixels();
    let args = Args(std::env::args().skip(1).collect());
    if args.has("--follow-screen") {
        gpu::follow_screen();
    }
    let r = match args.0.first().map(String::as_str) {
        Some("buffer") => buffer(&args),
        Some("check") => check(&args),
        _ => list(),
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn list() -> Result<()> {
    for (i, m) in gpu::monitors()?.iter().enumerate() {
        let (w, h) = m.size();
        println!("{i}: {} {w}x{h} @ {} Hz on {}{}", m.id, m.hz, m.adapter.name, if m.primary { " (primary)" } else { "" });
    }
    Ok(())
}

fn check(args: &Args) -> Result<()> {
    if args.has("--cores") {
        sysinfo::limit_cores(args.num("--cores", 2));
    }
    let monitor = gpu::monitors()?.into_iter().nth(args.num("--monitor", 0) as usize).map(|m| m.id);
    let report = cliper_engine::check::run(monitor, args.num("--each", 10), |s| eprintln!("{s}"))?;
    println!("{}", report.text(""));
    Ok(())
}

fn buffer(args: &Args) -> Result<()> {
    if args.has("--cores") {
        sysinfo::limit_cores(args.num("--cores", 2));
    }
    let level = *LEVELS.iter().find(|l| Some(l.id) == args.get("--level")).unwrap_or(&LEVELS[1]);
    let cfg = Config {
        level,
        buffer_secs: args.num("--secs", 30),
        ram_budget: (args.num("--ram", 128) as usize) << 20,
        spill_dir: std::env::temp_dir().join("cliper-spill"),
        audio: AudioSettings {
            mic: if args.has("--mic") { MicChoice::Default } else { MicChoice::Off },
            mic_gain: 1.0,
            sound: match (args.get("--split").and_then(|p| p.parse().ok()), args.get("--game-sound").and_then(|p| p.parse().ok())) {
                (Some(pid), _) => Sound::Separate(pid),
                (_, Some(pid)) => Sound::Game(pid),
                _ => Sound::Everything,
            },
        },
        allow_software: args.has("--software"),
        force_software: args.has("--software"),
        route: Route::ALL.into_iter().find(|r| args.get("--route").is_some_and(|v| format!("{r:?}").eq_ignore_ascii_case(v))),
        constant_load: args.has("--busy"),
    };
    let monitor = gpu::monitors()?.into_iter().nth(args.num("--monitor", 0) as usize).map(|m| m.id);
    let window = args.get("--window").and_then(|v| v.parse().ok());
    let engine = Engine::start(cfg, Target { monitor, window, ..Default::default() })?;
    if let Some(p) = args.get("--record") {
        std::thread::sleep(Duration::from_secs(1));
        engine.start_recording(PathBuf::from(p))?;
    }
    std::thread::sleep(Duration::from_millis(1500)); // starting up is not part of the measurement
    let threads = sysinfo::thread_times();
    let (t0, cpu0) = (Instant::now(), sysinfo::cpu_time());
    std::thread::sleep(Duration::from_secs(args.num("--run", 12) as u64));
    let cpu = (sysinfo::cpu_time() - cpu0).as_secs_f64() / t0.elapsed().as_secs_f64();
    println!("{:?}", engine.status());
    println!("{:?}", engine.stats());
    println!("cpu {:.2}% of one core, {:.2}% of the machine, {} MB private", cpu * 100.0, cpu * 100.0 / sysinfo::cores() as f64, sysinfo::private_bytes() >> 20);
    if args.has("--threads") {
        let mut sums = std::collections::BTreeMap::new();
        for (sign, list) in [(-1.0, threads), (1.0, sysinfo::thread_times())] {
            for (name, t) in list {
                *sums.entry(name).or_insert(0.0) += sign * t.as_secs_f64() * 1000.0 / t0.elapsed().as_secs_f64();
            }
        }
        println!("ms of processor time per second: {sums:.1?}");
    }
    if args.has("--record") {
        println!("recorded {:?}", engine.stop_recording()?);
    }
    if let Some(p) = args.get("--out") {
        let (tx, rx) = std::sync::mpsc::channel();
        let t = Instant::now();
        engine.save(args.num("--secs", 30), PathBuf::from(p), move |r| tx.send((r, t.elapsed())).unwrap());
        let (r, took) = rx.recv().unwrap();
        println!("saved in {took:?}: {:?}", r?);
    }
    Ok(())
}
