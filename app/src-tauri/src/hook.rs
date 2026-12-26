//! What the settings can ask about recording games directly. Belongs to `crates/game-hook`.

use crate::settings::Settings;
use crate::App;
use cliper_engine::direct::{self, Candidate, Reason};
use cliper_engine::gpu;
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

/// Named like this by `prepare.mjs`. A running game keeps the file open, so an update needs a new name.
const DLL: &str = concat!("cliper-game-hook-", env!("CARGO_PKG_VERSION"), ".dll");

/// A game on the list that could not be recorded directly the last time.
#[derive(Serialize)]
pub struct Trouble {
    name: String,
    why: &'static str,
    /// The person can solve it by confirming the warning about the anti-cheat.
    ask: bool,
}

/// Tells the engine what is allowed. Has to be called at the start and after every change.
pub fn apply(s: &Settings) {
    let dll = std::env::current_exe().unwrap_or_default().with_file_name(DLL);
    direct::allow(dll, if s.hook { s.hook_games.clone() } else { Vec::new() });
}

/// The kind of chip that has to come first for the included games. On laptops with two chips games
/// normally run on the fast one, until one turns out to run on the other.
fn chip(s: &Settings) -> Option<u32> {
    (s.hook && !s.hook_games.is_empty()).then(|| direct::needed_chip().or(s.hook_chip).unwrap_or(gpu::FAST))
}

/// Puts the chip of the included games first, because video encoders only start on that one. False
/// if there are none, and the screen decides. Must come before anything touches the graphics chips.
pub fn choose_chip(file: &Path) -> bool {
    let mut s = Settings::load(file, Path::new(""));
    let chip = chip(&s);
    match chip {
        Some(c) => gpu::prefer(c),
        // Not every screen tells which chip it needs. Then ours must not stay.
        None if s.hook_chip.is_some() => gpu::forget_screen(),
        None => return false,
    }
    if s.hook_chip != chip {
        s.hook_chip = chip;
        let _ = s.save(file);
    }
    chip.is_some()
}

/// Whether the included games need another chip than the one this Cliper was started with.
#[tauri::command(async)]
pub fn hook_needs_restart(me: State<'_, Arc<App>>) -> bool {
    let first = gpu::adapters().ok().and_then(|a| gpu::kind_of(a.first()?.luid));
    first.is_some() && chip(&me.settings()).is_some_and(|c| Some(c) != first)
}

#[tauri::command(async)]
pub fn hook_restart(app: AppHandle, me: State<'_, Arc<App>>) -> Result<(), String> {
    {
        let mut s = me.settings.lock().unwrap();
        s.hook_chip = chip(&s);
        s.save(&me.settings_file).map_err(|e| format!("The settings could not be saved: {e}"))?;
    }
    me.quit();
    std::env::set_var(crate::SHOW, "1");
    app.request_restart();
    Ok(())
}

#[tauri::command(async)]
pub fn hook_search(text: String) -> Vec<Candidate> {
    direct::search(&text, 40)
}

#[tauri::command(async)]
pub fn hook_running() -> Vec<Candidate> {
    direct::running()
}

#[tauri::command(async)]
pub fn hook_file(app: AppHandle) -> Result<Option<Candidate>, String> {
    let mut d = app.dialog().file().add_filter("Programs", &["exe"]);
    if let Some(w) = app.get_webview_window("main") {
        d = d.set_parent(&w);
    }
    let Some(path) = d.blocking_pick_file().and_then(|f| f.into_path().ok()) else { return Ok(None) };
    direct::from_file(&path).map(Some).map_err(String::from)
}

#[tauri::command(async)]
pub fn hook_troubles() -> Vec<Trouble> {
    direct::troubles().into_iter().map(|(name, r)| Trouble { name, why: r.text(), ask: r == Reason::AntiCheat }).collect()
}
