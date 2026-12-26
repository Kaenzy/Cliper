//! Check mode: lets a stand-in for a game run out of sight, records it at each quality level and
//! recommends the best one that leaves the game alone.

use crate::audio::{AudioSettings, MicChoice, Sound};
use crate::engine::{Config, Engine, Level, Stats, Status, Target, LEVELS};
use crate::standin::{Guest, Score};
use crate::sysinfo::{self, GpuMeter};
use crate::{gpu, ComGuard, Result};
use std::fmt::Write;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Trial {
    pub level: Level,
    /// The graphics chip the game ran on.
    pub chip: String,
    pub status: Status,
    pub stats: Stats,
    /// The game without and with the recorder.
    pub free: Score,
    pub with: Score,
    /// Percent of the whole processor, and of the graphics chip's 3D and video parts.
    pub cpu: f64,
    pub gpu_3d: f64,
    pub gpu_video: f64,
    /// New pictures per second.
    pub fresh: f64,
    /// Percent of the graphics chip that Windows needs to put pictures together, without and with
    /// the recorder.
    pub windows: (f64, f64),
}

impl Trial {
    pub fn skipped_percent(&self) -> f64 {
        let s = &self.stats;
        s.skipped as f64 * 100.0 / (s.fresh + s.repeated + s.skipped).max(1) as f64
    }

    /// Percent of its frames that a game loses when it keeps the chip fully busy.
    pub fn lost_percent(&self) -> f64 {
        ((1.0 - self.with.fps / self.free.fps.max(1.0)) * 100.0).max(0.0)
    }

    /// Light enough to leave the game alone. The game of the test takes all it can get, so most
    /// real ones lose less.
    pub fn is_comfortable(&self) -> bool {
        self.status.problem.is_none()
            && self.status.hardware
            && self.stats.fresh + self.stats.repeated > 0
            && self.cpu <= 5.0
            && self.gpu_video <= 60.0
            && self.skipped_percent() <= 2.0
            && self.lost_percent() <= 12.0
    }
}

pub struct Report {
    pub trials: Vec<Trial>,
    pub recommended: Level,
    /// False if even the lightest level was not comfortable.
    pub comfortable: bool,
    /// The recommended level with the game on the other graphics chips, for the text only.
    elsewhere: Vec<Trial>,
    facts: Vec<(String, String)>,
}

/// With this many seconds per level there is time to look at the other graphics chips too.
const THOROUGH: u32 = 5;
/// Starting up costs more than running, and only the running cost matters in a game.
const SETTLE: Duration = Duration::from_millis(1500);

/// Takes `each` seconds per level. `progress` receives short status lines.
pub fn run(monitor: Option<String>, each: u32, mut progress: impl FnMut(&str)) -> Result<Report> {
    let _com = ComGuard::new()?;
    let target = Target { monitor, ..Default::default() };
    let screen = target.screen()?;
    let mut trials: Vec<Trial> = Vec::new();
    // The game runs on the chip that also records. That is the hardest case.
    let mut game = Guest::start(&screen.adapter, &screen)?;
    'levels: for level in LEVELS {
        progress(&format!("Testing {} ({}p at {} fps)", level.name, level.height, level.fps));
        // Another program may need the graphics chip in the middle of a test. A bad result only
        // counts if it happens twice.
        for _ in 0..2 {
            let t = trial(&mut game, level, &target, &screen.adapter.name, each)?;
            let fine = t.is_comfortable();
            trials.push(t);
            if fine {
                continue 'levels;
            }
        }
        // Heavier levels cannot do better, and testing them would only make the PC stutter.
        break;
    }
    drop(game);
    let best = trials.iter().rev().find(|t| t.is_comfortable()).map(|t| t.level);
    let recommended = best.unwrap_or(LEVELS[0]);
    let mut elsewhere = Vec::new();
    for chip in gpu::adapters()?.iter().filter(|c| each >= THOROUGH && !gpu::same_luid(c.luid, screen.adapter.luid)) {
        progress(&format!("Testing a game on {}", chip.name));
        // Only a remark in the report, so a chip that cannot do it is no reason to give up.
        if let Ok(t) = Guest::start(chip, &screen).and_then(|mut g| trial(&mut g, recommended, &target, &chip.name, each)) {
            elsewhere.push(t);
        }
    }
    Ok(Report { facts: facts()?, recommended, comfortable: best.is_some(), trials, elsewhere })
}

fn trial(game: &mut Guest, level: Level, target: &Target, chip: &str, secs: u32) -> Result<Trial> {
    let cfg = Config {
        level,
        buffer_secs: 30,
        ram_budget: 128 << 20,
        spill_dir: std::env::temp_dir().join("Cliper"),
        audio: AudioSettings { sound: Sound::Everything, mic: MicChoice::Off, mic_gain: 1.0 },
        allow_software: true,
        force_software: false,
        route: None,
        constant_load: true,
    };
    let time = Duration::from_secs(secs as u64);
    let mut windows = sysinfo::process_named("dwm.exe").and_then(GpuMeter::new);
    let mut composing = || windows.as_mut().map_or(0.0, |m| m.read().0);
    // Right before each level, so that heat and changing clock speeds do not decide the result.
    let free = game.play(time / 2)?;
    let without = composing();

    let engine = Engine::start(cfg, Target { window: Some(game.window()), ..target.clone() })?;
    game.play(SETTLE)?;
    if engine.stats().fresh < level.fps as u64 / 2 {
        // Windows does not mirror the hidden window here. Then the screen has to do.
        engine.set_target(target.clone());
        game.play(SETTLE)?;
    }
    let mut meter = GpuMeter::new(std::process::id());
    composing();
    let (before, t, cpu) = (engine.stats(), Instant::now(), sysinfo::cpu_time());
    let with = game.play(time)?;
    let (gpu_3d, gpu_video) = meter.as_mut().map_or((0.0, 0.0), |m| m.read());
    let during = composing();
    let (secs, used) = (t.elapsed().as_secs_f64(), (sysinfo::cpu_time() - cpu).as_secs_f64());
    let mut stats = engine.stats();
    stats.fresh -= before.fresh;
    stats.repeated -= before.repeated;
    stats.skipped -= before.skipped;
    Ok(Trial {
        level,
        chip: chip.into(),
        status: engine.status(),
        fresh: stats.fresh as f64 / secs,
        stats,
        free,
        with,
        cpu: used / secs * 100.0 / sysinfo::cores() as f64,
        gpu_3d,
        gpu_video,
        windows: (without, during),
    })
}

/// Describes the PC without anything that identifies its owner.
pub fn facts() -> Result<Vec<(String, String)>> {
    let gb = |b: u64| format!("{:.1} GB", b as f64 / (1u64 << 30) as f64);
    let (total, free) = sysinfo::memory();
    let mut f = vec![
        ("Windows".to_string(), sysinfo::windows_version()),
        ("Processor".into(), format!("{} ({} threads)", sysinfo::cpu_name(), sysinfo::cores())),
        ("Memory".into(), format!("{}, {} free", gb(total), gb(free))),
        (
            "Drive C".into(),
            match sysinfo::is_hard_drive('C') {
                Some(true) => "hard drive",
                Some(false) => "SSD",
                None => "unknown type",
            }
            .into(),
        ),
        (
            "Power".into(),
            match sysinfo::on_battery() {
                Some(true) => "laptop, on battery",
                Some(false) => "laptop, plugged in",
                None => "desktop",
            }
            .into(),
        ),
    ];
    for a in gpu::adapters()? {
        let encoders: Vec<String> = gpu::Gpu::new(&a).map(|g| crate::encoder::choices(&g, false).into_iter().map(|c| c.name).collect()).unwrap_or_default();
        let list = if encoders.is_empty() { "no H.264 encoder".to_string() } else { encoders.join(", ") };
        f.push(("Graphics".into(), format!("{} ({}): {list}", a.name, gb(a.video_memory as u64))));
    }
    for m in gpu::monitors()? {
        let (w, h) = m.size();
        f.push(("Screen".into(), format!("{w}x{h} at {} Hz on {}", m.hz, m.adapter.name)));
    }
    Ok(f)
}

impl Trial {
    fn text(&self) -> String {
        let (s, free, with) = (&self.status, &self.free, &self.with);
        let mut o = format!("{} ({}x{} at {} fps), game on {}\n", self.level.name, s.width, s.height, self.level.fps, self.chip);
        if let Some(p) = &s.problem {
            let _ = writeln!(o, "  Problem: {p}");
        }
        let _ = writeln!(o, "  Game: {:.0} -> {:.0} fps ({:.0}% lost), slowest frames {:.1} -> {:.1} ms", free.fps, with.fps, self.lost_percent(), free.slowest, with.slowest);
        let _ = writeln!(o, "  Recorded: {:.1} new pictures per second, {:.1}% skipped, delay {:.0} ms", self.fresh, self.skipped_percent(), self.stats.latency_ms);
        let _ = writeln!(o, "  Encoder: {}, picture: {}", s.encoder, s.source);
        for n in &s.notes {
            let _ = writeln!(o, "  Not used: {n}");
        }
        let _ = writeln!(o, "  Processor {:.1}%, graphics {:.1}%, video encoder {:.1}%, Windows itself {:.1}% -> {:.1}%", self.cpu, self.gpu_3d, self.gpu_video, self.windows.0, self.windows.1);
        o
    }
}

impl Report {
    /// `games` tells how recording went in the last real games.
    pub fn text(&self, games: &str) -> String {
        let mut o = String::from("Cliper check report\n===================\n\n");
        for (k, v) in &self.facts {
            let _ = writeln!(o, "{k:<11}{v}");
        }
        o.push('\n');
        for t in &self.trials {
            let _ = writeln!(o, "{}  {}", t.text(), if t.is_comfortable() { "Comfortable" } else { "Too heavy for smooth gaming" });
        }
        for t in &self.elsewhere {
            o.push_str(&t.text());
        }
        let _ = writeln!(o, "\nRecommended: {}{}", self.recommended.name, if self.comfortable { "" } else { " (games may slow down a little)" });
        if !games.is_empty() {
            let _ = write!(o, "\nLast games\n----------\n{games}");
        }
        o.push_str("\nThis report contains no names of people, file paths or serial numbers. Nothing was sent anywhere.\n");
        o
    }
}
