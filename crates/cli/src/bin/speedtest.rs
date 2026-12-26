//! Measures what recording costs a game on this computer, for each way Cliper can record.
//!
//! A stand-in game fills the screen for two minutes and draws as fast as it can, while the real
//! recording engine runs next to it in its own process. The result is a text file next to the
//! program. Nothing is saved from the screen and nothing is sent anywhere.

use cliper_engine::audio::{AudioSettings, MicChoice, Sound};
use cliper_engine::engine::{Config, Engine, Target, LEVELS};
use cliper_engine::route::Route;
use cliper_engine::standin::{Score, StandIn};
use cliper_engine::{check, gpu, sysinfo, Result};
use std::io::{Read, Write as _};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How to record: a quality level and a route. Without a route the engine chooses.
const WAYS: [&[&str]; 5] = [&["high"], &["light"], &["high", "mirror"], &["high", "duplication"], &["high", "screen"]];
const PLAY: Duration = Duration::from_secs(3);
const SETTLE: Duration = Duration::from_millis(1800);

/// Set while developing: a window nobody can see and shorter runs, to see that everything works.
fn unseen() -> bool {
    std::env::var_os("CLIPER_UNSEEN").is_some()
}

fn main() {
    sysinfo::use_real_pixels();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "record") {
        if let Err(e) = record(&args[1..]) {
            println!("could not record: {e}");
        }
        return;
    }
    if args.first().is_some_and(|a| a == "try") {
        if let Err(e) = try_one(&args[1..]) {
            println!("failed: {e}");
        }
        return;
    }
    println!("Cliper speed test. The screen turns dark for about two minutes. Any key or click stops it.");
    println!("Тест скорости Cliper. Экран станет тёмным примерно на две минуты. Любая клавиша или клик остановит тест.\n");
    gpu::follow_screen();
    let text = test().unwrap_or_else(|e| format!("The test failed: {e}\n"));
    gpu::forget_screen();
    println!("{text}");
    let file = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("Cliper speed test.txt")));
    match file {
        Some(f) if std::fs::write(&f, &text).is_ok() => println!("Saved / Сохранено: {}", f.display()),
        _ => println!("Could not save the file. Please copy the text above. / Скопируйте текст выше."),
    }
    if !args.iter().any(|a| a == "--no-wait") {
        println!("Press Enter to close / Нажмите Enter");
        let _ = std::io::stdin().read(&mut [0]);
    }
}

/// The recorder's side: runs until the test closes its input, then says how it went.
fn record(args: &[String]) -> Result<()> {
    let has = |k: &str| args.iter().any(|a| a == k);
    let level = *LEVELS.iter().find(|l| has(l.id)).unwrap_or(&LEVELS[0]);
    let cfg = Config {
        level,
        buffer_secs: 10,
        ram_budget: 128 << 20,
        spill_dir: std::env::temp_dir().join("Cliper"),
        audio: AudioSettings { sound: Sound::Everything, mic: MicChoice::Off, mic_gain: 1.0 },
        allow_software: false,
        force_software: false,
        route: Route::ALL.into_iter().find(|r| has(&format!("{r:?}").to_lowercase())),
        constant_load: false,
    };
    let window = args.iter().find_map(|a| a.strip_prefix("game=")).and_then(|v| v.parse().ok());
    let engine = Engine::start(cfg, Target { window, ..Default::default() })?;
    std::thread::sleep(Duration::from_secs(1)); // starting up is not part of the measurement
    let (began, before) = (Instant::now(), engine.stats());
    let _ = std::io::stdin().read(&mut [0]);
    let (status, mut s, secs) = (engine.status(), engine.stats(), began.elapsed().as_secs_f64());
    s.fresh -= before.fresh;
    s.skipped -= before.skipped;
    match status.problem {
        Some(p) => println!("problem: {p}"),
        None => println!("{}, {}, {:.1} new pictures per second, {} skipped, delay {:.0} ms", status.encoder, status.source, s.fresh as f64 / secs, s.skipped, s.latency_ms),
    }
    for note in status.notes {
        println!("    {note}");
    }
    if let Some(p) = args.iter().find_map(|a| a.strip_prefix("save=")) {
        let (tx, rx) = std::sync::mpsc::channel();
        engine.save(10, p.into(), move |r| drop(tx.send(r)));
        println!("saved: {:?}", rx.recv());
    }
    Ok(())
}

/// For developing: plays a few seconds with one way of recording, such as
/// `try high mirror chip=nvidia save=x.mp4`.
fn try_one(args: &[String]) -> Result<()> {
    let monitor = gpu::monitors()?.into_iter().find(|m| m.primary).ok_or_else(|| cliper_engine::Error::new("No main screen"))?;
    let chip = args.iter().find_map(|a| a.strip_prefix("chip=")).unwrap_or_default().to_lowercase();
    let chips = gpu::adapters()?;
    let chip = chips.iter().find(|c| c.name.to_lowercase().contains(&chip)).unwrap_or(&chips[0]);
    let Some(mut game) = StandIn::start(chip, &monitor, !unseen())? else { return Ok(()) };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Some(m) = measure(&mut game, &args)? {
        println!("{}: {}\n{}", chip.name, args.join(" "), m.text());
    }
    Ok(())
}

struct Measured {
    free: Score,
    with: Score,
    /// Percent of the chip's 3D and video parts that the recorder uses.
    load: (f64, f64),
    /// What Windows needs to put the screen together, without and with the recorder.
    windows: (f64, f64),
    said: String,
}

impl Measured {
    fn text(&self) -> String {
        let (free, with) = (&self.free, &self.with);
        let change = (with.fps / free.fps - 1.0) * 100.0;
        format!(
            "    {:.0} -> {:.0} fps ({change:+.1}%), slowest frames {:.1} -> {:.1} ms\n    graphics {:.1}%, video {:.1}%, Windows itself {:.1}% -> {:.1}%\n    {}",
            free.fps, with.fps, free.slowest, with.slowest, self.load.0, self.load.1, self.windows.0, self.windows.1, self.said.trim()
        )
    }
}

fn test() -> Result<String> {
    use std::fmt::Write;
    let mut o = String::from("Cliper speed test\n=================\n\n");
    for (k, v) in check::facts()? {
        let _ = writeln!(o, "{k:<11}{v}");
    }
    let monitor = gpu::monitors()?.into_iter().find(|m| m.primary).ok_or_else(|| cliper_engine::Error::new("No main screen"))?;
    for chip in gpu::adapters()? {
        let _ = writeln!(o, "\nGame on {}", chip.name);
        let Some(mut game) = StandIn::start(&chip, &monitor, !unseen())? else { return Ok(stopped(o)) };
        for args in WAYS {
            let Some(m) = measure(&mut game, args)? else { return Ok(stopped(o)) };
            let _ = writeln!(o, "  {}{}\n{}", args.join(", "), if args.len() == 1 { " (as in Cliper)" } else { "" }, m.text());
        }
    }
    o.push_str("\nThis file contains no names, file paths or serial numbers. Nothing was sent anywhere.\n");
    Ok(o)
}

fn stopped(mut o: String) -> String {
    o.push_str("\nStopped before the end.\n");
    o
}

/// Plays without and with the recorder. `None` if the user stopped the test.
fn measure(game: &mut StandIn, args: &[&str]) -> Result<Option<Measured>> {
    let play = if unseen() { PLAY / 2 } else { PLAY };
    let mut windows = sysinfo::process_named("dwm.exe").and_then(sysinfo::GpuMeter::new);
    let mut composing = || windows.as_mut().map_or(0.0, |m| m.read().0);
    // Right before each route, so that heat and changing clock speeds do not decide the result.
    let Some(free) = game.play(play)? else { return Ok(None) };
    let before = composing();
    let mut recorder = Command::new(std::env::current_exe()?).arg("record").args(args).arg(format!("game={}", game.window())).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let mut input = recorder.stdin.take();
    let settled = game.play(if unseen() { SETTLE / 2 } else { SETTLE })?;
    let mut meter = sysinfo::GpuMeter::new(recorder.id());
    composing();
    let with = if settled.is_some() { game.play(play)? } else { None };
    let (load, during) = (meter.as_mut().map_or((0.0, 0.0), |m| m.read()), composing());
    if let Some(i) = &mut input {
        let _ = i.write_all(b"\n");
    }
    drop(input);
    let said = String::from_utf8_lossy(&recorder.wait_with_output()?.stdout).into_owned();
    Ok(with.map(|with| Measured { free, with, load, windows: (before, during), said }))
}
