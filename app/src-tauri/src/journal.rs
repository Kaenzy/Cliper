//! Notes on how recording went in the last games. The check report shows them, so that one file can
//! explain a problem on a computer nobody else can look at. They never leave this computer by
//! themselves.

use cliper_engine::engine::{Engine, Level, Stats, Status, Target};
use cliper_engine::sysinfo::{self, GpuMeter};
use cliper_engine::{capture::size_of_rect, gpu};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_IDLE};

/// The first seconds of a game are loading screens.
const WARM_UP: Duration = Duration::from_secs(20);
/// Windows' counters add up by themselves. So this takes a glance at its start and one at its end.
const LOOK: Duration = Duration::from_secs(30);
/// Shorter visits say nothing, unless something went wrong.
const SHORT: Duration = Duration::from_secs(60);

#[derive(Serialize, Deserialize)]
struct Entry {
    game: String,
    text: String,
}

pub struct Journal {
    file: PathBuf,
    entries: Mutex<Vec<Entry>>,
}

impl Journal {
    pub fn open(file: PathBuf) -> Journal {
        // The first look at the counters makes Windows load the names of all of them, which takes
        // up to a second of processor time. That must not happen during a game.
        let _ = std::thread::Builder::new().name("cliper-counters".into()).spawn(|| {
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_IDLE) };
            drop(GpuMeter::new(std::process::id()));
        });
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        Journal { file, entries: Mutex::new(serde_json::from_str(&text).unwrap_or_default()) }
    }

    /// Keeps the last visit to each of the last ten games.
    pub fn add(&self, game: &str, text: String) {
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|e| e.game != game);
        entries.insert(0, Entry { game: game.into(), text });
        entries.truncate(10);
        let _ = std::fs::write(&self.file, serde_json::to_string_pretty(&*entries).unwrap_or_default());
    }

    pub fn text(&self) -> String {
        self.entries.lock().unwrap().iter().map(|e| format!("{}{}", e.game, e.text)).collect()
    }
}

/// Watches one game while it is recorded.
#[derive(Default)]
pub struct Observer {
    view: String,
    routes: Vec<String>,
    notes: Vec<String>,
    played: Duration,
    /// Since when the game has been in front without a break.
    since: Option<Instant>,
    look: Option<Look>,
    found: String,
}

/// A closer look at one stretch of the game.
struct Look {
    at: Instant,
    stats: Stats,
    cpu: Duration,
    meters: Vec<(&'static str, GpuMeter)>,
}

fn note(list: &mut Vec<String>, what: &str) {
    if !what.is_empty() && list.len() < 6 && !list.iter().any(|l| l == what) {
        list.push(what.into());
    }
}

impl Observer {
    /// Called about once per second while the game is recorded.
    pub fn round(&mut self, engine: &Engine, status: &Status, target: &Target, pid: Option<u32>) {
        self.view = view(target);
        note(&mut self.routes, &status.source);
        status.notes.iter().for_each(|n| note(&mut self.notes, n));
        let since = *self.since.get_or_insert_with(Instant::now);
        if !self.found.is_empty() {
            return;
        }
        match &mut self.look {
            None if since.elapsed() > WARM_UP => {
                let programs = [("Game", pid), ("Cliper", Some(std::process::id())), ("Windows", sysinfo::process_named("dwm.exe"))];
                let meters = programs.into_iter().filter_map(|(who, id)| Some((who, GpuMeter::new(id?)?))).collect();
                self.look = Some(Look { at: Instant::now(), stats: engine.stats(), cpu: sysinfo::cpu_time(), meters });
            }
            Some(l) if l.at.elapsed() > LOOK => {
                self.found = l.result(&engine.stats());
                self.look = None;
            }
            _ => {}
        }
    }

    /// The game went to the background, which would spoil a measurement.
    pub fn interrupt(&mut self) {
        self.played += self.since.take().map_or(Duration::ZERO, |t| t.elapsed());
        self.look = None;
    }

    pub fn trouble(&mut self, what: &str) {
        note(&mut self.notes, &format!("Problem: {what}"));
    }

    /// Sums the visit up. `None` if there is nothing worth telling.
    pub fn finish(mut self, level: Level, status: &Status, date: [u16; 6]) -> Option<String> {
        self.interrupt();
        if self.played < SHORT && self.notes.is_empty() {
            return None;
        }
        let [y, m, d, h, min, _] = date;
        let mut o = format!(", {y}-{m:02}-{d:02} {h:02}:{min:02}, {} min, {}\n", self.played.as_secs() / 60, self.view);
        let _ = writeln!(o, "  {} ({}x{} at {} fps), {}, {}", level.name, status.width, status.height, status.fps, status.encoder, self.routes.join(", then "));
        o.push_str(&self.found);
        for n in &self.notes {
            let _ = writeln!(o, "  {n}");
        }
        Some(o)
    }
}

impl Look {
    fn result(&mut self, now: &Stats) -> String {
        let secs = self.at.elapsed().as_secs_f64();
        let (fresh, skipped) = (now.fresh - self.stats.fresh, now.skipped - self.stats.skipped);
        let cpu = (sysinfo::cpu_time() - self.cpu).as_secs_f64() / secs * 100.0 / sysinfo::cores() as f64;
        let mut o = format!("  {:.1} new pictures per second, {:.1} skipped, delay {:.0} ms, processor {cpu:.1}%\n", fresh as f64 / secs, skipped as f64 / secs, now.latency_ms);
        let chips = gpu::adapters().unwrap_or_default();
        for (who, meter) in &mut self.meters {
            for (luid, render, video) in meter.chips() {
                let name = chips.iter().find(|c| gpu::same_luid(c.luid, luid)).map_or("another chip", |c| &c.name);
                if render + video >= 0.5 {
                    let _ = writeln!(o, "  {who}: {render:.0}% of {name}, video part {video:.0}%");
                }
            }
        }
        o
    }
}

fn view(t: &Target) -> String {
    match t.area.map(size_of_rect) {
        Some((w, h)) => format!("in a window of {w}x{h}"),
        None if t.exclusive => "full screen, on its own".into(),
        None => "full screen".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cliper_engine::engine::LEVELS;

    #[test]
    fn keeps_the_last_visit_to_each_game() {
        let dir = std::env::temp_dir().join("cliper-journal-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("games.json");
        let _ = std::fs::remove_file(&file);
        let j = Journal::open(file.clone());
        j.add("Minecraft", ", first\n".into());
        for n in 0..9 {
            j.add(&format!("Game {n}"), "\n".into());
        }
        j.add("Minecraft", ", second\n".into());
        let text = Journal::open(file.clone()).text();
        assert!(text.starts_with("Minecraft, second\nGame 8\n") && !text.contains("first"), "{text}");
        assert_eq!(text.lines().count(), 10);
        std::fs::write(&file, "{ broken").unwrap();
        assert_eq!(Journal::open(file).text(), "");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_tells_what_is_worth_knowing() {
        let status = Status { width: 1920, height: 1080, fps: 60, encoder: "Encoder".into(), ..Default::default() };
        let date = [2026, 12, 23, 15, 4, 0];
        let visit = |secs| Observer { view: "full screen".into(), routes: vec!["mirrored game".into()], played: Duration::from_secs(secs), ..Default::default() };
        assert_eq!(visit(30).finish(LEVELS[2], &status, date), None);
        assert_eq!(
            visit(600).finish(LEVELS[2], &status, date).unwrap(),
            ", 2026-12-23 15:04, 10 min, full screen\n  High (1920x1080 at 60 fps), Encoder, mirrored game\n"
        );
        let mut bad = visit(5);
        bad.trouble("The disk is full");
        bad.trouble("The disk is full");
        assert!(bad.finish(LEVELS[2], &status, date).unwrap().ends_with("mirrored game\n  Problem: The disk is full\n"));
    }
}
