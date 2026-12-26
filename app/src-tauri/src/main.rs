//! Cliper keeps the last moments of a game ready and saves them at the press of a key.
//!
//! The recorder lives in this process and in the tray. The dashboard is a web page that only
//! exists while its window is open, so it costs nothing during a game.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod edit;
mod export;
mod games;
#[cfg(feature = "game-hook")]
mod hook;
mod hotkeys;
mod jobs;
mod journal;
mod library;
mod media;
mod names;
mod net;
mod recorder;
#[cfg(test)]
mod render_tests;
mod settings;
mod share;
mod shell;
mod toast;
mod tray;
mod youtube;

use cliper_engine::gpu;
use hotkeys::Hotkeys;
use jobs::{Jobs, State};
use library::{Clip, Library};
use recorder::Recorder;
use settings::{Settings, Window};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData, FOLDERID_Videos};
use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};

/// Tells the dashboard that something changed. Does nothing while it is closed.
pub type Notify = Arc<dyn Fn(&'static str, serde_json::Value) + Send + Sync>;

pub struct App {
    settings: Arc<Mutex<Settings>>,
    settings_file: PathBuf,
    pictures: PathBuf,
    /// What the browser engine stores.
    webview: PathBuf,
    /// Short-lived files, emptied at every start.
    scratch: PathBuf,
    library: Arc<Library>,
    recorder: Arc<Recorder>,
    jobs: Jobs,
    youtube: youtube::YouTube,
    hotkeys: Hotkeys,
    keys: Mutex<[bool; 3]>,
    scanning: Arc<AtomicBool>,
    notify: Notify,
}

/// The folders for the settings, for everything else Cliper keeps, and for the clips.
fn folders(data: &str) -> [PathBuf; 3] {
    let folder = |id| shell::known_folder(id).unwrap_or_else(std::env::temp_dir);
    match std::env::var_os("CLIPER_HOME").map(PathBuf::from) {
        // Everything in one place, for trying things out without touching the real library.
        Some(home) => ["settings", "local", "clips"].map(|d| home.join(d)),
        // The installer uses `Cliper` in the local folder for the program itself. It offers to
        // delete the data when Cliper is uninstalled, and expects it under this name.
        None => [folder(&FOLDERID_RoamingAppData).join(data), folder(&FOLDERID_LocalAppData).join(data), folder(&FOLDERID_Videos).join("Cliper")],
    }
}

const SETTINGS: &str = "settings.json";

impl App {
    fn start(app: &AppHandle) -> Result<Arc<App>, Box<dyn std::error::Error>> {
        let [roaming, local, clips] = folders(&app.config().identifier);
        let (pictures, scratch) = (local.join("pictures"), local.join("scratch"));
        let _ = std::fs::remove_dir_all(&scratch);
        for d in [&roaming, &local, &scratch] {
            std::fs::create_dir_all(d)?;
        }
        let settings_file = roaming.join(SETTINGS);
        let settings = Arc::new(Mutex::new(Settings::load(&settings_file, &clips)));
        #[cfg(feature = "game-hook")]
        hook::apply(&settings.lock().unwrap());
        let library = Arc::new(Library::open(&roaming.join("library.db"), &pictures)?);
        for dir in [&pictures, &scratch] {
            app.asset_protocol_scope().allow_directory(dir, false)?;
        }

        let (handle, later) = (app.clone(), media::Later::start(library.clone()));
        let notify: Notify = Arc::new(move |name, value| {
            match name {
                "live" => {
                    tray::update(&handle);
                    later.allow(value["game"].is_null());
                }
                "library" => later.look(),
                _ => {}
            }
            let _ = handle.emit(name, value);
        });
        let journal = journal::Journal::open(local.join("games.json"));
        let recorder = Recorder::start(settings.clone(), library.clone(), notify.clone(), journal, local.join("buffer"), clips);

        let (handle, speaker) = (app.clone(), recorder.clone());
        let jobs = Jobs::new(notify.clone(), move |j| {
            // The open dashboard shows this itself.
            if handle.get_webview_window("main").is_none() {
                match j.state {
                    State::Done => speaker.say(&format!("{} finished", j.action), &j.title, toast::Mood::Good),
                    State::Failed => speaker.say(&format!("{} failed", j.action), &j.error, toast::Mood::Bad),
                    _ => {}
                }
            }
        });
        let r = recorder.clone();
        let hotkeys = Hotkeys::start(move |a| r.act(a));
        let youtube = youtube::YouTube::new(library.clone(), Box::new(youtube::WindowsVault("Cliper/YouTube")));
        let me = Arc::new(App {
            settings,
            settings_file,
            pictures,
            webview: local.join("webview"),
            scratch,
            library,
            recorder,
            jobs,
            youtube,
            hotkeys,
            keys: Mutex::new([true; 3]),
            scanning: Arc::default(),
            notify,
        });
        me.set_keys(&me.settings());
        Ok(me)
    }

    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    fn clip(&self, id: i64) -> Result<Clip, String> {
        self.library.clip(id).map_err(|e| e.to_string())?.ok_or("This clip is no longer in the library.".into())
    }

    fn set_keys(&self, s: &Settings) {
        // Before the first run is finished, the keys belong to other programs.
        let keys = if s.ready { [&s.save_key, &s.record_key, &s.mute_key].map(String::clone) } else { Default::default() };
        *self.keys.lock().unwrap() = self.hotkeys.set(keys);
    }

    /// Takes over new settings, stores them, and tells which hotkeys work.
    fn apply(&self, app: &AppHandle, mut new: Settings) -> Result<[bool; 3], String> {
        new.tidy();
        let old = self.settings();
        new.window = old.window;
        #[cfg(feature = "game-hook")]
        {
            new.hook_chip = old.hook_chip;
        }
        if new.folder != old.folder {
            std::fs::create_dir_all(&new.folder).map_err(|e| format!("This folder cannot be used: {e}"))?;
        }
        new.save(&self.settings_file).map_err(|e| format!("The settings could not be saved: {e}"))?;
        *self.settings.lock().unwrap() = new.clone();
        #[cfg(feature = "game-hook")]
        hook::apply(&new);
        if new.autostart != old.autostart {
            shell::set_autostart(new.autostart);
        }
        let keys = |s: &Settings| (s.ready, s.save_key.clone(), s.record_key.clone(), s.mute_key.clone());
        if keys(&new) != keys(&old) {
            self.set_keys(&new);
        }
        if new.theme != old.theme {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_theme(theme(&new));
            }
        }
        if new.folder != old.folder || new.ready != old.ready {
            self.scan_soon();
        }
        self.recorder.rules_changed();
        tray::update(app);
        Ok(*self.keys.lock().unwrap())
    }

    /// Looks for new and missing files without holding anything up.
    fn scan_soon(&self) {
        if self.scanning.swap(true, Relaxed) {
            return;
        }
        let (library, folder, notify, scanning) = (self.library.clone(), self.settings().folder, self.notify.clone(), self.scanning.clone());
        std::thread::spawn(move || {
            if library.scan(&folder).unwrap_or(false) {
                notify("library", serde_json::Value::Null);
            }
            scanning.store(false, Relaxed);
        });
    }

    fn quit(&self) {
        for j in self.jobs.list() {
            self.jobs.cancel(j.id);
        }
        self.recorder.shut_down();
        let mut patience = 40;
        while self.jobs.is_busy() && patience > 0 {
            std::thread::sleep(Duration::from_millis(50));
            patience -= 1;
        }
    }
}

fn theme(s: &Settings) -> Option<tauri::Theme> {
    match s.theme.as_str() {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    }
}

/// Shows a window that has finished loading.
fn reveal(w: &WebviewWindow) {
    if unseen() {
        if let Some(h) = shell::hwnd(w) {
            let _ = unsafe { ShowWindow(h, SW_SHOWNOACTIVATE) };
        }
        return;
    }
    let _ = w.show();
    let _ = w.set_focus();
}

/// Automatic tests work with a window outside of the screen, so that they disturb nobody.
fn unseen() -> bool {
    cfg!(debug_assertions) && std::env::var_os("CLIPER_UNSEEN").is_some()
}

/// Shows the dashboard, creating it if necessary. Must not run on the main thread.
fn open_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let me = app.state::<Arc<App>>();
    let s = me.settings();
    let Window { width, height, maximized } = s.window;
    let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Cliper")
        .inner_size(width.max(MIN.0), height.max(MIN.1))
        .min_inner_size(MIN.0, MIN.1)
        .center()
        .maximized(maximized)
        .decorations(false)
        .theme(theme(&s))
        .background_color(if s.theme == "light" { tauri::window::Color(247, 247, 248, 255) } else { tauri::window::Color(14, 15, 17, 255) })
        // Appears once the page has something to show.
        .visible(false)
        .disable_drag_drop_handler()
        .browser_extensions_enabled(false)
        .data_directory(me.webview.clone());
    if unseen() {
        window = window.position(-20000.0, 0.0).skip_taskbar(true).focusable(false).focused(false);
    }
    match window.build() {
        Ok(w) => {
            // If the page does not report back, an empty window is still better than none.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                if !w.is_visible().unwrap_or(true) {
                    reveal(&w);
                }
            });
        }
        Err(e) => me.recorder.say("The dashboard could not open", &e.to_string(), toast::Mood::Bad),
    }
}

const MIN: (f64, f64) = (960.0, 600.0);

/// Set when Cliper starts itself again, so that the dashboard comes back.
const SHOW: &str = "CLIPER_SHOW";

fn main() {
    // The check starts this program a second time, as a stand-in for a game.
    if cliper_engine::standin::was_guest() {
        return;
    }
    // Must come before anything touches the graphics chips.
    let context = tauri::generate_context!();
    #[cfg(feature = "game-hook")]
    let chosen = hook::choose_chip(&folders(&context.config().identifier)[0].join(SETTINGS));
    #[cfg(not(feature = "game-hook"))]
    let chosen = false;
    if !chosen {
        gpu::follow_screen();
    }
    let hidden = std::env::args().any(|a| a == "--hidden") && std::env::var_os(SHOW).is_none();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            let app = app.clone();
            std::thread::spawn(move || open_window(&app));
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::reveal,
            commands::start,
            commands::screens,
            commands::microphones,
            commands::programs,
            commands::save_settings,
            commands::pick_folder,
            commands::save_clip,
            commands::toggle_recording,
            commands::set_paused,
            commands::dismiss_hint,
            commands::check_quality,
            commands::save_report,
            commands::clips,
            commands::pictures,
            commands::rename,
            commands::favourite,
            commands::delete,
            commands::copy_files,
            commands::show_in_folder,
            commands::open_clips_folder,
            commands::drag,
            commands::copy_text,
            commands::open_url,
            commands::open_clip,
            commands::film,
            commands::waves,
            commands::save_edit,
            commands::plan_export,
            commands::codecs,
            commands::export,
            commands::share,
            commands::cancel_job,
            commands::retry_job,
            commands::clear_jobs,
            commands::uploads,
            commands::set_visibility,
            commands::delete_upload,
            commands::forget_upload,
            commands::youtube_connect,
            commands::youtube_cancel,
            commands::youtube_disconnect,
            #[cfg(feature = "game-hook")]
            hook::hook_search,
            #[cfg(feature = "game-hook")]
            hook::hook_running,
            #[cfg(feature = "game-hook")]
            hook::hook_file,
            #[cfg(feature = "game-hook")]
            hook::hook_troubles,
            #[cfg(feature = "game-hook")]
            hook::hook_needs_restart,
            #[cfg(feature = "game-hook")]
            hook::hook_restart,
        ])
        .setup(move |app| {
            let me = App::start(app.handle())?;
            let show = !hidden || !me.settings().ready;
            app.manage(me);
            tray::create(app.handle())?;
            if show {
                let handle = app.handle().clone();
                std::thread::spawn(move || open_window(&handle));
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                let me = window.state::<Arc<App>>();
                let scale = window.scale_factor().unwrap_or(1.0);
                let maximized = window.is_maximized().unwrap_or(false);
                let mut s = me.settings.lock().unwrap();
                if let Ok(size) = window.inner_size().map(|p| p.to_logical::<f64>(scale)) {
                    // Keep the last normal size, so that leaving full size works next time.
                    s.window = if maximized { Window { maximized, ..s.window } } else { Window { width: size.width, height: size.height, maximized } };
                    let _ = s.save(&me.settings_file);
                }
            }
        })
        .build(context)
        .expect("Cliper could not start");
    app.run(|_, event| {
        // Closing the dashboard removes it from memory. Cliper itself stays in the tray.
        if let RunEvent::ExitRequested { code: None, api, .. } = event {
            api.prevent_exit();
        }
    });
}
