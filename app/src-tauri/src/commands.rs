//! What the dashboard can ask for. Each command is a thin wrapper; the work happens elsewhere.
//! They all run off the main thread (`async`), so a slow disk never freezes the window.

use crate::edit::Edit;
use crate::export::{self, Codec, Plan, Preset, Temporary, Tracks};
use crate::jobs::{Job, Kind, Outcome};
use crate::library::{Clip, Upload};
use crate::media::{self, Film};
use crate::recorder::Live;
use crate::settings::{Program, Settings};
use crate::share::{Item, Litterbox, UploadProvider};
use crate::youtube::Account;
use crate::{games, names, net, shell, App};
use cliper_engine::{audio, check, engine, gpu, mp4, sysinfo, ComGuard};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

type Me<'a> = State<'a, Arc<App>>;
type Res<T> = Result<T, String>;

fn text(e: impl ToString) -> String {
    e.to_string()
}

#[derive(Serialize)]
pub struct Level {
    id: &'static str,
    name: &'static str,
    height: u32,
    fps: u32,
    /// The usual average of the picture.
    mbit: u32,
}

#[derive(Serialize)]
pub struct Screen {
    id: String,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Start {
    settings: Settings,
    keys: [bool; 3],
    live: Live,
    levels: Vec<Level>,
    clips: Vec<Clip>,
    uploads: Vec<Upload>,
    jobs: Vec<Job>,
    account: Account,
    pictures: PathBuf,
    can_record_game: bool,
    has_battery: bool,
    version: &'static str,
}

/// The page has something to show.
#[tauri::command(async)]
pub fn reveal(window: tauri::WebviewWindow) {
    crate::reveal(&window);
}

/// Everything the dashboard needs to draw itself, in one trip.
#[tauri::command(async)]
pub fn start(me: Me) -> Res<Start> {
    let levels = engine::LEVELS.iter().map(|l| Level { id: l.id, name: l.name, height: l.height, fps: l.fps, mbit: l.mean / 1_000_000 });
    me.scan_soon();
    Ok(Start {
        settings: me.settings(),
        keys: *me.keys.lock().unwrap(),
        live: me.recorder.live(),
        levels: levels.collect(),
        clips: me.library.clips().map_err(text)?,
        uploads: me.library.uploads().map_err(text)?,
        jobs: me.jobs.list(),
        account: me.youtube.account(),
        pictures: me.pictures.clone(),
        can_record_game: audio::can_record_one_program(),
        has_battery: sysinfo::on_battery().is_some(),
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[tauri::command(async)]
pub fn screens() -> Vec<Screen> {
    let list = gpu::monitors().unwrap_or_default();
    let name = |i: usize, m: &gpu::Monitor| {
        let (w, h) = m.size();
        format!("Screen {} ({w} × {h}){}", i + 1, if m.primary { ", main" } else { "" })
    };
    list.iter().enumerate().map(|(i, m)| Screen { name: name(i, m), id: m.id.clone() }).collect()
}

#[tauri::command(async)]
pub fn microphones() -> Vec<Screen> {
    let _com = ComGuard::new();
    audio::microphones().unwrap_or_default().into_iter().map(|(id, name)| Screen { id, name }).collect()
}

#[tauri::command(async)]
pub fn programs() -> Vec<Program> {
    games::open_programs()
}

/// Applies new settings. The answer says which hotkeys work.
#[tauri::command(async)]
pub fn save_settings(app: AppHandle, me: Me, settings: Settings) -> Res<[bool; 3]> {
    me.apply(&app, settings)
}

#[tauri::command(async)]
pub fn pick_folder(app: AppHandle) -> Option<PathBuf> {
    let mut d = app.dialog().file();
    if let Some(w) = app.get_webview_window("main") {
        d = d.set_parent(&w);
    }
    d.blocking_pick_folder()?.into_path().ok()
}

// ---------------------------------------------------------------------------------------------
// Recording

#[tauri::command(async)]
pub fn save_clip(me: Me) {
    me.recorder.save();
}

#[tauri::command(async)]
pub fn toggle_recording(me: Me) {
    me.recorder.toggle_recording();
}

#[tauri::command(async)]
pub fn set_paused(me: Me, paused: bool) {
    me.recorder.set_paused(paused);
}

#[tauri::command(async)]
pub fn dismiss_hint(me: Me) {
    me.recorder.dismiss_hint();
}

#[derive(Serialize)]
pub struct Checked {
    level: &'static str,
    comfortable: bool,
    /// False if there is no hardware encoder.
    hardware: bool,
    report: String,
}

/// Tries the quality levels on this computer for a few seconds each.
#[tauri::command(async)]
pub fn check_quality(app: AppHandle, me: Me, seconds: u32) -> Res<Checked> {
    let notify = me.notify.clone();
    let screen = me.settings().screen;
    let r = me.recorder.alone(|| {
        let r = check::run(screen, seconds.clamp(2, 30), |line| notify("check", line.into())).map_err(text)?;
        // Whoever pressed "Start" before the test was over gets its result too, even if the window is closed.
        let mut s = me.settings();
        if s.ready && s.auto_level && s.level != r.recommended.id {
            s.level = r.recommended.id.into();
            me.apply(&app, s)?;
            notify("level", r.recommended.id.into());
        }
        Res::Ok(r)
    })?;
    let hardware = r.trials.iter().any(|t| t.status.hardware);
    Ok(Checked { level: r.recommended.id, comfortable: r.comfortable, hardware, report: r.text(&me.recorder.journal.text()) })
}

/// Saves the check report next to the clips and shows it, ready to be sent to someone.
#[tauri::command(async)]
pub fn save_report(me: Me, report: String) -> Res<()> {
    let folder = me.settings().folder;
    let file = folder.join("Cliper check report.txt");
    std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&file, report.replace('\n', "\r\n"))).map_err(text)?;
    shell::show_in_folder(&file).map_err(text)
}

// ---------------------------------------------------------------------------------------------
// Library

#[tauri::command(async)]
pub fn clips(me: Me) -> Res<Vec<Clip>> {
    me.library.clips().map_err(text)
}

/// Makes the pictures of a clip. Refuses while a game needs the computer.
#[tauri::command(async)]
pub fn pictures(me: Me, id: i64) -> Res<()> {
    if me.recorder.is_playing() {
        return Err("playing".into());
    }
    media::pictures(&me.library, &me.clip(id)?)
}

#[tauri::command(async)]
pub fn rename(me: Me, id: i64, title: String) -> Res<Vec<Clip>> {
    me.library.rename(id, &title).map_err(|e| format!("The file could not be renamed: {e}"))?;
    clips(me)
}

#[tauri::command(async)]
pub fn favourite(me: Me, ids: Vec<i64>, on: bool) -> Res<()> {
    me.library.set_favourite(&ids, on).map_err(text)
}

/// Deletes the files, or moves them to the Recycle Bin. Uploads stay online.
#[tauri::command(async)]
pub fn delete(me: Me, ids: Vec<i64>, forever: bool) -> Res<Vec<Clip>> {
    let clips = ids.iter().map(|id| me.clip(*id)).collect::<Res<Vec<_>>>()?;
    let files: Vec<PathBuf> = clips.iter().map(|c| c.path.clone()).filter(|p| p.exists()).collect();
    let done = match files.is_empty() {
        true => Ok(()),
        _ if forever => shell::erase(&files),
        _ => shell::recycle(&files),
    };
    let gone: Vec<i64> = clips.iter().filter(|c| !c.path.exists()).map(|c| c.id).collect();
    me.library.forget(&gone);
    if let Err(e) = done {
        (me.notify)("library", Value::Null);
        return Err(text(e));
    }
    me.library.clips().map_err(text)
}

fn paths(me: &App, ids: &[i64], file: Option<PathBuf>) -> Res<Vec<PathBuf>> {
    let list: Vec<PathBuf> = match file {
        // Only finished exports, never an arbitrary path from the page.
        Some(f) => me.jobs.list().into_iter().filter_map(|j| j.outcome.path).filter(|p| *p == f).take(1).collect(),
        None => ids.iter().map(|id| me.clip(*id).map(|c| c.path)).collect::<Res<_>>()?,
    };
    if list.is_empty() || list.iter().any(|p| !p.exists()) { Err("The file is no longer there.".into()) } else { Ok(list) }
}

#[tauri::command(async)]
pub fn copy_files(me: Me, ids: Vec<i64>, file: Option<PathBuf>) -> Res<()> {
    shell::copy_files(&paths(&me, &ids, file)?).map_err(text)
}

#[tauri::command(async)]
pub fn show_in_folder(me: Me, ids: Vec<i64>, file: Option<PathBuf>) -> Res<()> {
    let list = paths(&me, &ids, file)?;
    let _com = ComGuard::new();
    shell::show_in_folder(&list[0]).map_err(text)
}

#[tauri::command(async)]
pub fn open_clips_folder(me: Me) {
    let folder = me.settings().folder;
    let _ = std::fs::create_dir_all(&folder);
    shell::open_folder(&folder);
}

/// Hands files to Windows' drag and drop. Has to run on the window's own thread.
#[tauri::command]
pub fn drag(app: AppHandle, me: Me, ids: Vec<i64>, file: Option<PathBuf>) -> Res<()> {
    let list = paths(&me, &ids, file)?;
    let window = app.get_webview_window("main").and_then(|w| shell::hwnd(&w)).ok_or("no window")?;
    shell::drag_files(window, &list).map_err(text)
}

#[tauri::command(async)]
pub fn copy_text(value: String) -> Res<()> {
    shell::copy_text(&value).map_err(text)
}

#[tauri::command(async)]
pub fn open_url(url: String) {
    shell::open_url(&url);
}

// ---------------------------------------------------------------------------------------------
// Editor

#[derive(Serialize)]
pub struct Opened {
    clip: Clip,
    keyframes: Vec<f64>,
}

#[tauri::command(async)]
pub fn open_clip(app: AppHandle, me: Me, id: i64) -> Res<Opened> {
    let clip = me.clip(id)?;
    let info = mp4::probe(&clip.path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "The file is gone. Is its drive connected?".to_string(),
        _ => format!("The file cannot be opened: {e}"),
    })?;
    app.asset_protocol_scope().allow_file(&clip.path).map_err(text)?;
    Ok(Opened { clip, keyframes: info.keyframes })
}

#[tauri::command(async)]
pub fn film(me: Me, id: i64) -> Res<Film> {
    let clip = me.clip(id)?;
    let keyframes = mp4::probe(&clip.path).map_err(text)?.keyframes.len();
    media::film(&me.library, &clip, keyframes)
}

#[tauri::command(async)]
pub fn waves(me: Me, id: i64) -> Res<Vec<PathBuf>> {
    media::waves(&me.library, &me.clip(id)?)
}

#[tauri::command(async)]
pub fn save_edit(me: Me, id: i64, edit: Option<Edit>) -> Res<()> {
    me.library.set_edit(id, edit.as_ref()).map_err(text)
}

// ---------------------------------------------------------------------------------------------
// Export and share

struct Ready {
    clip: Clip,
    edit: Edit,
    plan: Plan,
}

fn ready(me: &App, id: i64, edit: Option<Edit>, preset: &Preset) -> Res<Ready> {
    let clip = me.clip(id)?;
    let info = mp4::probe(&clip.path).map_err(|e| format!("The file cannot be opened: {e}"))?;
    let edit = edit.or(clip.edit.clone()).unwrap_or_default().tidy(clip.seconds, clip.tracks.len());
    let plan = export::plan(&clip, &info.keyframes, &edit, preset)?;
    Ok(Ready { clip, edit, plan })
}

/// What an export would look like: size, dimensions, and where the cuts really land.
#[tauri::command(async)]
pub fn plan_export(me: Me, id: i64, edit: Option<Edit>, preset: Preset) -> Res<Plan> {
    ready(&me, id, edit, &preset).map(|r| r.plan)
}

/// Which video formats this computer can make in reasonable time.
#[tauri::command(async)]
pub fn codecs() -> Vec<Codec> {
    [Codec::H264, Codec::Hevc, Codec::Av1, Codec::Vp9].into_iter().filter(|c| export::encoder(*c).is_some()).collect()
}

fn file_name(p: &Path) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().into()
}

/// Queues exports. With `keep`, the result becomes a new clip in the library.
#[tauri::command(async)]
pub fn export(me: Me, ids: Vec<i64>, edit: Option<Edit>, preset: Preset, keep: bool) -> Res<()> {
    for id in ids {
        let Ready { clip, edit, plan } = ready(&me, id, edit.clone(), &preset)?;
        let app = me.inner().clone();
        let action = if keep { "Save" } else { preset.name() };
        let word = match (keep, edit.is_simple() && !edit.changes_sound()) {
            (false, _) => preset.name(),
            (_, true) => "trim",
            _ => "edit",
        };
        let name = format!("{} ({})", file_name(&clip.path), word);
        let folder = if keep { clip.path.parent().map(Path::to_path_buf).unwrap_or_default() } else { me.settings().folder.join("Exports") };
        let discord = matches!(preset, Preset::Discord { .. } | Preset::Gif { mb: Some(_) });
        me.jobs.add(Kind::Export, action, &clip.label().to_string(), move |t| {
            let out = names::free_path(&folder, &name, &plan.format, |p| p.exists());
            t.step("Exporting");
            let size = export::render(&clip, &edit, &plan, if keep { Tracks::All } else { Tracks::One }, &out, t)?;
            if keep {
                if let Some(new) = app.library.add(&out, clip.made) {
                    let _ = app.library.inherit(new.id, &clip);
                }
                (app.notify)("library", Value::Null);
            }
            let mut o = export::outcome(out.clone(), size);
            if discord && shell::copy_files(&[out]).is_ok() {
                o.note += ", copied. Paste it into Discord with Ctrl+V.";
            }
            Ok(o)
        });
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Destination {
    provider: String,
    title: String,
    visibility: String,
    hours: u32,
}

/// Uploads a clip as it looks in the editor, then copies the link.
#[tauri::command(async)]
pub fn share(me: Me, id: i64, edit: Option<Edit>, exact: bool, to: Destination) -> Res<()> {
    let Ready { clip, edit, plan } = ready(&me, id, edit, &Preset::Original { exact })?;
    let app = me.inner().clone();
    let youtube = to.provider == "youtube";
    let title = if to.title.trim().is_empty() { clip.label().to_string() } else { to.title.trim().to_string() };
    me.jobs.add(Kind::Upload, if youtube { "YouTube" } else { "Link" }, &title.clone(), move |t| {
        // A copy without separate tracks, cut-off parts or information about this computer.
        t.step("Preparing");
        let copy = Temporary(app.scratch.join(format!("{}.mp4", net::random(12))));
        export::render(&clip, &edit, &plan, Tracks::One, &copy.0, t)?;
        let item = Item { file: &copy.0, title: &title, visibility: &to.visibility, hours: to.hours };
        let link = if youtube { app.youtube.upload(&item, t)? } else { Litterbox::default().upload(&item, t)? };
        let upload = Upload {
            id: 0,
            title: title.clone(),
            provider: to.provider.clone(),
            remote: link.remote,
            url: link.url.clone(),
            visibility: link.visibility,
            made: shell::unix_ms(),
            expires: link.expires,
            gone: false,
            seconds: plan.seconds,
        };
        app.library.add_upload(&upload, clip.id).map_err(text)?;
        (app.notify)("uploads", Value::Null);
        let copied = shell::copy_text(&link.url).is_ok();
        Ok(Outcome { path: None, url: Some(link.url), note: if copied { "Link copied" } else { "Uploaded" }.into() })
    });
    Ok(())
}

#[tauri::command(async)]
pub fn cancel_job(me: Me, id: u32) {
    me.jobs.cancel(id);
}

#[tauri::command(async)]
pub fn retry_job(me: Me, id: u32) {
    me.jobs.retry(id);
}

/// Takes one finished job, or all of them, off the list.
#[tauri::command(async)]
pub fn clear_jobs(me: Me, id: Option<u32>) {
    me.jobs.clear(id);
}

// ---------------------------------------------------------------------------------------------
// Uploads

#[tauri::command(async)]
pub fn uploads(me: Me) -> Res<Vec<Upload>> {
    me.library.uploads().map_err(text)
}

#[tauri::command(async)]
pub fn set_visibility(me: Me, upload: i64, visibility: String) -> Res<Vec<Upload>> {
    me.youtube.set_visibility(upload, &visibility)?;
    uploads(me)
}

#[tauri::command(async)]
pub fn delete_upload(me: Me, upload: i64) -> Res<Vec<Upload>> {
    me.youtube.delete(upload)?;
    uploads(me)
}

/// Removes an entry from the list. The video itself is not touched.
#[tauri::command(async)]
pub fn forget_upload(me: Me, upload: i64) -> Res<Vec<Upload>> {
    me.library.forget_upload(upload).map_err(text)?;
    uploads(me)
}

#[tauri::command(async)]
pub fn youtube_connect(me: Me) -> Res<Account> {
    me.youtube.connect(shell::open_url)?;
    Ok(me.youtube.account())
}

#[tauri::command(async)]
pub fn youtube_cancel(me: Me) {
    me.youtube.cancel_connect();
}

#[tauri::command(async)]
pub fn youtube_disconnect(me: Me) -> Res<Account> {
    me.youtube.disconnect()?;
    Ok(me.youtube.account())
}
