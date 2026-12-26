//! The icon next to the clock.

use crate::recorder::State;
use crate::{open_window, App};
use std::sync::Arc;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{include_image, AppHandle, Manager};

const IDLE: Image<'_> = include_image!("icons/tray-idle.png");
const READY: Image<'_> = include_image!("icons/tray-ready.png");
const RECORDING: Image<'_> = include_image!("icons/tray-recording.png");

struct Items {
    status: MenuItem<tauri::Wry>,
    save: MenuItem<tauri::Wry>,
    record: MenuItem<tauri::Wry>,
    pause: MenuItem<tauri::Wry>,
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str, on: bool| MenuItem::with_id(app, id, text, on, None::<&str>);
    let items = Items {
        status: item("status", "Starting", false)?,
        save: item("save", "Save clip", true)?,
        record: item("record", "Start recording", true)?,
        pause: item("pause", "Pause", true)?,
    };
    let line = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(
        app,
        &[&items.status, &line()?, &item("open", "Open Cliper", true)?, &items.save, &items.record, &items.pause, &line()?, &item("quit", "Quit", true)?],
    )?;
    app.manage(items);
    TrayIconBuilder::with_id("tray")
        .icon(IDLE)
        .tooltip("Cliper")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let (app, id) = (app.clone(), event.id().0.clone());
            // These take a moment, and the menu must not freeze.
            std::thread::spawn(move || {
                let me = app.state::<Arc<App>>().inner().clone();
                match id.as_str() {
                    "open" => open_window(&app),
                    "save" => me.recorder.save(),
                    "record" => me.recorder.toggle_recording(),
                    "pause" => me.recorder.set_paused(me.recorder.live().why != crate::recorder::BY_HAND),
                    "quit" => {
                        me.quit();
                        app.exit(0);
                    }
                    _ => {}
                }
            });
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                let app = tray.app_handle().clone();
                std::thread::spawn(move || open_window(&app));
            }
        })
        .build(app)?;
    update(app);
    Ok(())
}

/// Brings icon, tooltip and menu in line with what the recorder does.
pub fn update(app: &AppHandle) {
    let (Some(me), Some(items), Some(tray)) = (app.try_state::<Arc<App>>(), app.try_state::<Items>(), app.tray_by_id("tray")) else { return };
    let (live, s) = (me.recorder.live(), me.settings());
    let game = live.game.clone().unwrap_or_default();
    let recording = live.recording_since.is_some();
    let text = match live.state {
        _ if recording => format!("Recording {game}"),
        State::Off => "Not set up yet".into(),
        State::Waiting => "Waiting for a game".into(),
        State::Buffering => format!("Ready: {game}"),
        State::Paused => format!("Paused: {}", live.why),
        State::Problem => format!("Problem: {}", live.why),
    };
    let key = |name: &str, key: &str| if key.is_empty() { name.to_string() } else { format!("{name}\t{key}") };
    let _ = items.status.set_text(&text);
    let _ = items.save.set_text(key("Save clip", &s.save_key));
    let _ = items.save.set_enabled(matches!(live.state, State::Buffering | State::Paused) && live.game.is_some());
    let _ = items.record.set_text(key(if recording { "Stop recording" } else { "Start recording" }, &s.record_key));
    let _ = items.pause.set_text(if live.why == crate::recorder::BY_HAND { "Resume" } else { "Pause" });
    let _ = items.pause.set_enabled(s.ready);
    let _ = items.record.set_enabled(s.ready);
    // Windows cuts tooltips at 127 characters.
    let _ = tray.set_tooltip(Some(format!("Cliper\n{}", text.chars().take(110).collect::<String>())));
    let _ = tray.set_icon(Some(match live.state {
        _ if recording => RECORDING,
        State::Buffering => READY,
        _ => IDLE,
    }));
}
