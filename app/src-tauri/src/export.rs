//! Turns a clip and its edit into a finished file. `plan` decides everything and can be shown to
//! the user first; `render` then runs FFmpeg.

use crate::edit::{Crop, Edit, Part};
use crate::jobs::{Outcome, Ticket};
use crate::library::Clip;
use crate::media::{self, args};
use cliper_engine::gpu;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    Hevc,
    Av1,
    Vp9,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    High,
    Medium,
    Low,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Preset {
    /// Full quality. Copies the recording if possible; `exact` cuts to the frame by re-encoding.
    Original { exact: bool },
    Discord { mb: f64 },
    Small,
    Vertical,
    /// With `mb` it becomes as small as it has to.
    Gif { mb: Option<f64> },
    Audio,
    Advanced { format: String, codec: Codec, height: Option<u32>, fps: Option<u32>, quality: Quality, mb: Option<f64> },
}

impl Preset {
    pub fn name(&self) -> &'static str {
        match self {
            Preset::Original { .. } => "Full quality",
            Preset::Discord { .. } => "Discord",
            Preset::Small => "Small file",
            Preset::Vertical => "Vertical",
            Preset::Gif { mb: None } => "GIF",
            Preset::Gif { .. } => "GIF for Discord",
            Preset::Audio => "Sound only",
            Preset::Advanced { .. } => "Custom",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// What really ends up in the file. Lossless cuts begin at the keyframe before the wish.
    pub parts: Vec<Part>,
    pub crop: Option<Crop>,
    pub seconds: f64,
    pub shape: Shape,
    pub format: String,
    /// `None` copies the picture as it is.
    pub codec: Option<Codec>,
    pub kbps: u32,
    pub audio_kbps: u32,
    /// Expected size in bytes.
    pub size: u64,
    /// The size that must not be exceeded.
    pub limit: Option<u64>,
}

const AUDIO: u32 = 160;

/// The best looking picture size and frame rate for a bitrate, measured with VMAF on fast scenes of
/// three games. Below about 9 Mbit/s, half the frame rate looks far better than half the bits per
/// frame: fewer blocks and less noise when the camera turns.
fn shape_for(kbps: u32, source: Shape) -> Shape {
    let (height, fps) = match kbps {
        12000.. => (1080, 60),
        9000.. => (720, 60),
        5000.. => (1080, 30),
        1000.. => (720, 30),
        500.. => (540, 30),
        _ => (360, 30),
    };
    fit(source, height, fps)
}

fn scale(s: Shape, k: f64) -> Shape {
    let even = |v: u32| ((v as f64 * k / 2.0).round() as u32 * 2).max(2);
    Shape { width: even(s.width), height: even(s.height), fps: s.fps }
}

/// Shrinks a picture to a height and frame rate. Never enlarges it.
fn fit(source: Shape, height: u32, fps: u32) -> Shape {
    // Portrait pictures are measured by their width, so that 720p means the same detail.
    let short = source.width.min(source.height);
    Shape { fps: source.fps.min(fps), ..scale(source, (height as f64 / short as f64).min(1.0)) }
}

/// Bits a picture needs to look right, for free choice of size and quality.
fn kbps_for(s: Shape, q: Quality, codec: Codec) -> u32 {
    // Twice the frame rate needs clearly less than twice the bits.
    let pixels = s.width as f64 * s.height as f64 * 30.0 * (s.fps as f64 / 30.0).powf(0.7);
    let bits = match q {
        Quality::High => 0.36,
        Quality::Medium => 0.18,
        Quality::Low => 0.09,
    };
    let saving = match codec {
        Codec::H264 => 1.0,
        Codec::Hevc | Codec::Vp9 => 0.7,
        Codec::Av1 => 0.6,
    };
    (pixels * bits * saving / 1000.0).max(150.0) as u32
}

/// A crop with the given proportions, as large as possible and centred on the old one.
pub fn crop_to(aspect: f64, clip: &Clip, old: Option<Crop>) -> Crop {
    let picture = clip.width as f64 / clip.height as f64;
    let old = old.unwrap_or(Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
    let (mut w, mut h) = (old.w, old.w * picture / aspect);
    if h > old.h {
        (w, h) = (old.h * aspect / picture, old.h);
    }
    Crop { x: old.x + (old.w - w) / 2.0, y: old.y + (old.h - h) / 2.0, w, h }
}

/// Decides how a file will be made. `keyframes` are the places where a lossless cut can start.
pub fn plan(clip: &Clip, keyframes: &[f64], edit: &Edit, preset: &Preset) -> Result<Plan, String> {
    let seconds = edit.seconds();
    let has_sound = !clip.tracks.is_empty();
    let audio = if has_sound { AUDIO } else { 0 };
    let mut crop = edit.crop;
    if *preset == Preset::Vertical {
        crop = Some(crop_to(9.0 / 16.0, clip, crop));
    }
    let full = crop.unwrap_or(Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
    let source = Shape {
        width: ((clip.width as f64 * full.w / 2.0).round() as u32 * 2).max(16),
        height: ((clip.height as f64 * full.h / 2.0).round() as u32 * 2).max(16),
        fps: clip.fps.round().clamp(1.0, 240.0) as u32,
    };
    let bytes = |video: u32, audio: u32, secs: f64| ((video + audio) as f64 * 1000.0 / 8.0 * secs * 1.01) as u64 + 4096;
    let file = |format: &str, codec: Codec, shape: Shape, kbps: u32| Plan {
        parts: edit.parts.clone(),
        crop,
        seconds,
        shape,
        format: format.into(),
        codec: Some(codec),
        kbps,
        audio_kbps: audio,
        size: bytes(kbps, audio, seconds),
        limit: None,
    };
    let source_kbps = (clip.bytes as f64 * 8.0 / 1000.0 / clip.seconds.max(0.1)) as u32;
    // Fills a file size, or explains why that cannot work.
    let sized = |format: &str, codec: Codec, mb: f64, shape: Option<Shape>| -> Result<Plan, String> {
        let limit = (mb * 1e6) as u64;
        // Three percent stay free for the container and for encoders that miss their target.
        let total = limit as f64 * 0.97 * 8.0 / 1000.0 / seconds;
        let audio = match total as u32 {
            _ if !has_sound => 0,
            2000.. => AUDIO,
            700.. => 96,
            _ => 64,
        };
        let kbps = (total as u32).saturating_sub(audio);
        if kbps < 200 {
            let most = limit as f64 * 0.97 * 8.0 / 1000.0 / (200 + audio) as f64;
            return Err(format!("Too long for {mb} MB. Keep it under {} and it fits.", time(most)));
        }
        // More bits than the recording has would only make the file bigger.
        let kbps = kbps.min(source_kbps.max(1000));
        let shape = shape.unwrap_or_else(|| shape_for(kbps, source));
        Ok(Plan { audio_kbps: audio, size: bytes(kbps, audio, seconds).min(limit), limit: Some(limit), ..file(format, codec, shape, kbps) })
    };
    Ok(match preset {
        Preset::Original { exact } if edit.is_simple() && (!exact || starts_cleanly(clip, keyframes, edit)) => {
            let p = edit.parts[0];
            let start = keyframes.iter().copied().rfind(|k| *k <= p.start + 0.002).unwrap_or(0.0);
            let seconds = p.end - start;
            Plan {
                parts: vec![Part { start, end: p.end }],
                codec: None,
                seconds,
                size: (clip.bytes as f64 * seconds / clip.seconds.max(0.1)) as u64,
                ..file("mp4", Codec::H264, source, source_kbps)
            }
        }
        // A second encoding needs some headroom to stay invisible.
        Preset::Original { .. } => file("mp4", Codec::H264, source, (kbps_for(source, Quality::High, Codec::H264) * 3 / 2).min(source_kbps.max(4000) * 5 / 4)),
        Preset::Discord { mb } => sized("mp4", Codec::H264, *mb, None)?,
        Preset::Small => {
            let shape = fit(source, 720, 30);
            file("mp4", Codec::H264, shape, kbps_for(shape, Quality::Medium, Codec::H264).min(4000))
        }
        Preset::Vertical => {
            // Phones show 720 x 1280 without a visible difference to more, and it exports much faster.
            let shape = Shape { width: 720, height: 1280, fps: source.fps.min(60) };
            file("mp4", Codec::H264, shape, 8000)
        }
        Preset::Gif { .. } if seconds > 60.0 => return Err("GIFs get huge. Keep it under a minute, or use Small file.".into()),
        Preset::Gif { mb } => {
            let mut shape = Shape { fps: 15.min(source.fps), ..scale(source, (480.0 / source.width.max(source.height) as f64).min(1.0)) };
            let size = |s: Shape| (s.width * s.height * s.fps) as f64 * GIF_BYTES * seconds;
            let limit = mb.map(|mb| (mb * 1e6) as u64);
            if let Some(limit) = limit {
                let room = limit as f64 * 0.85;
                if size(shape) > room * 1.6 {
                    shape.fps = shape.fps.min(10);
                }
                shape = scale(shape, (room / size(shape)).sqrt().min(1.0));
            }
            let size = (size(shape) as u64).min(limit.unwrap_or(u64::MAX));
            Plan { codec: None, audio_kbps: 0, kbps: 0, size, limit, ..file("gif", Codec::H264, shape, 0) }
        }
        Preset::Audio if !has_sound => return Err("This clip has no sound.".into()),
        Preset::Audio => Plan { codec: None, kbps: 0, audio_kbps: 192, size: bytes(0, 192, seconds), ..file("mp3", Codec::H264, source, 0) },
        Preset::Advanced { format, codec, height, fps, quality, mb } => {
            let format = if ["mp4", "mkv", "mov", "webm"].contains(&format.as_str()) { format.as_str() } else { "mp4" };
            let codec = match (format, codec) {
                ("webm", Codec::H264 | Codec::Hevc) => Codec::Vp9,
                ("mov", Codec::Vp9 | Codec::Av1) => Codec::H264,
                (_, c) => *c,
            };
            let chosen = height.is_some() || fps.is_some();
            let shape = fit(source, height.unwrap_or(4320), fps.unwrap_or(source.fps));
            match mb {
                Some(mb) => sized(format, codec, mb.clamp(0.5, 100_000.0), chosen.then_some(shape))?,
                None => file(format, codec, shape, kbps_for(shape, *quality, codec)),
            }
        }
    })
}

/// Bytes per pixel and picture, measured on three games with our palette settings: 0.45 to 0.71.
const GIF_BYTES: f64 = 0.55;

/// Whether an exact cut needs no re-encoding because it starts at a keyframe anyway.
fn starts_cleanly(clip: &Clip, keyframes: &[f64], edit: &Edit) -> bool {
    let start = edit.parts[0].start;
    let frame = 1.0 / clip.fps.max(1.0);
    start < 0.002 || keyframes.iter().any(|k| (k - start).abs() < frame / 2.0)
}

pub fn time(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s < 60 { format!("{s} seconds") } else { format!("{}:{:02} minutes", s / 60, s % 60) }
}

/// Encoders for a codec, best first. Which ones work depends on the graphics chip and its driver.
/// FFmpeg's own hardware encoders need a recent driver; those of Windows (`_mf`) also take old ones.
fn encoders(codec: Codec, vendors: &[u32]) -> Vec<&'static str> {
    let hardware: &[(u32, &str)] = match codec {
        Codec::H264 => &[(0x10DE, "h264_nvenc"), (0x8086, "h264_qsv"), (0x1002, "h264_amf")],
        Codec::Hevc => &[(0x10DE, "hevc_nvenc"), (0x8086, "hevc_qsv"), (0x1002, "hevc_amf")],
        Codec::Av1 => &[(0x10DE, "av1_nvenc"), (0x8086, "av1_qsv"), (0x1002, "av1_amf")],
        Codec::Vp9 => &[(0x8086, "vp9_qsv")],
    };
    let mut v: Vec<&str> = hardware.iter().filter(|(id, _)| vendors.contains(id)).map(|(_, n)| *n).collect();
    v.extend(match codec {
        // Windows' software encoder looked better than OpenH264 in our tests, and it is faster.
        Codec::H264 => ["h264_mf", "h264_mf:software"].as_slice(),
        Codec::Av1 => &["libsvtav1"],
        Codec::Vp9 => &["libvpx-vp9"],
        // Without hardware, HEVC takes far too long to be useful.
        Codec::Hevc => &["hevc_mf"],
    });
    v
}

/// The best working encoder. Tries a few tiny pictures once and remembers the answer.
pub fn encoder(codec: Codec) -> Option<&'static str> {
    static FOUND: Mutex<Option<HashMap<Codec, Option<&'static str>>>> = Mutex::new(None);
    let mut found = FOUND.lock().unwrap();
    *found.get_or_insert_default().entry(codec).or_insert_with(|| {
        let vendors: Vec<u32> = gpu::adapters().unwrap_or_default().iter().map(|a| a.vendor).collect();
        encoders(codec, &vendors).into_iter().find(|name| {
            let mut a = args(["-f", "lavfi", "-i", "color=black:s=640x360:r=30:d=0.2,format=nv12"]);
            a.extend(encoder_args(name, 1000));
            a.extend(args(["-f", "null", "-"]));
            media::run(&a, false, &AtomicBool::new(false), |_| {}).is_ok()
        })
    })
}

fn encoder_args(name: &str, kbps: u32) -> Vec<String> {
    let tune: &[&str] = match name {
        "h264_nvenc" | "hevc_nvenc" | "av1_nvenc" => &["-preset", "p6", "-tune", "hq", "-rc", "vbr", "-multipass", "qres", "-rc-lookahead", "20"],
        "h264_qsv" | "hevc_qsv" | "av1_qsv" | "vp9_qsv" => &["-preset", "slow"],
        "h264_amf" | "hevc_amf" | "av1_amf" => &["-quality", "quality", "-rc", "vbr_peak"],
        "h264_mf" | "hevc_mf" => &["-hw_encoding", "1", "-rate_control", "pc_vbr"],
        "h264_mf:software" => &["-hw_encoding", "0", "-rate_control", "cbr"],
        "libsvtav1" => &["-preset", "9"],
        "libvpx-vp9" => &["-deadline", "realtime", "-cpu-used", "6", "-row-mt", "1", "-tile-columns", "2"],
        _ => &[],
    };
    let mut a = args(["-c:v", name.trim_end_matches(":software")]);
    a.extend(tune.iter().map(|s| s.to_string()));
    a.extend(args(["-b:v", &format!("{kbps}k")]));
    if name != "libsvtav1" {
        a.extend(args(["-maxrate", &format!("{}k", kbps * 3 / 2), "-bufsize", &format!("{}k", kbps * 2)]));
    }
    if name.ends_with("nvenc") && name != "av1_nvenc" {
        a.extend(args(["-bf", if name == "h264_nvenc" { "3" } else { "0" }]));
    }
    if name.starts_with("hevc") {
        a.extend(args(["-tag:v", "hvc1"]));
    }
    a
}

/// Which sound goes into the file.
#[derive(Clone, Copy, PartialEq)]
pub enum Tracks {
    /// Only what players play by default.
    One,
    /// All of them, so that the new clip can be edited again.
    All,
}

/// Builds the FFmpeg command for a plan, without the output file. GIFs take two rounds: without a
/// `palette` the command makes one, with it the GIF itself.
fn command(clip: &Clip, plan: &Plan, edit: &Edit, encoder: &str, tracks: Tracks, palette: Option<&Path>) -> Vec<String> {
    let input = clip.path.to_string_lossy().to_string();
    let mut a = Vec::new();
    for p in &plan.parts {
        a.extend(args(["-ss", &format!("{:.6}", p.start), "-t", &format!("{:.6}", p.end - p.start), "-i", &input]));
    }
    if let Some(p) = palette {
        a.extend(args(["-i", &p.to_string_lossy()]));
    }
    let sound = plan.audio_kbps > 0 && !clip.tracks.is_empty();
    // Tracks that were cut on their own are put together apart from the picture.
    let alone = sound && !edit.sounds.is_empty();
    let video = plan.format != "mp3";
    let keep_all = tracks == Tracks::All && !edit.changes_sound();
    // Tracks to write: their number in the clip, or a new mix.
    let outputs: Vec<Option<usize>> = match (sound, keep_all, edit.changes_sound()) {
        (false, ..) => vec![],
        (_, true, _) => (0..clip.tracks.len()).map(Some).collect(),
        (_, _, true) => vec![None],
        _ => vec![Some(0)],
    };
    let copy_video = video && plan.codec.is_none() && plan.format == "mp4";
    let copy_sound = copy_video && !edit.changes_sound();
    let mut graph: Vec<String> = Vec::new();
    let parts = plan.parts.len();
    for (i, p) in plan.parts.iter().enumerate() {
        if video && !copy_video {
            let mut f = Vec::new();
            if let Some(c) = plan.crop {
                f.push(format!("crop=trunc(iw*{:.6}/2)*2:trunc(ih*{:.6}/2)*2:iw*{:.6}:ih*{:.6}", c.w, c.h, c.x, c.y));
            }
            f.push(format!("fps={}", plan.shape.fps));
            let s = plan.shape;
            f.push(format!("scale={}:{}:flags={},setsar=1", s.width, s.height, if plan.format == "gif" { "area" } else { "lanczos" }));
            graph.push(format!("[{i}:v:0]{}[v{i}]", f.join(",")));
        }
        if copy_sound || alone {
            continue;
        }
        for (n, out) in outputs.iter().enumerate() {
            let label = format!("a{i}_{n}");
            // A tiny fade hides the click that a hard cut in a sound wave makes.
            let length = p.end - p.start;
            let fade = if parts > 1 { format!(",afade=t=in:d=0.004,afade=t=out:st={:.4}:d=0.004", length - 0.004) } else { String::new() };
            let line = format!("aresample=async=1:first_pts=0,apad=whole_dur={length:.6},atrim=end={length:.6}");
            match out {
                Some(t) => graph.push(format!("[{i}:a:{t}]{line}{fade}[{label}]")),
                None => {
                    let first = clip.tracks.len() - edit.volumes.len();
                    let on: Vec<(usize, f64)> = edit.volumes.iter().copied().enumerate().filter(|(_, v)| *v > 0.0).collect();
                    for (t, v) in &on {
                        graph.push(format!("[{i}:a:{}]{line},volume={v:.3}[m{i}_{t}]", first + t));
                    }
                    let inputs: String = on.iter().map(|(t, _)| format!("[m{i}_{t}]")).collect();
                    graph.push(match on.len() {
                        0 => format!("anullsrc=r=48000:cl=stereo,atrim=end={length:.6}[{label}]"),
                        n => format!("{inputs}amix=inputs={n}:normalize=0,alimiter=limit=0.97:level=0{fade}[{label}]"),
                    });
                }
            }
        }
    }
    let (picture, sounds) = (video && !copy_video, if copy_sound || alone { 0 } else { outputs.len() });
    if parts > 1 && (picture || sounds > 0) {
        let mut join = String::new();
        for i in 0..parts {
            join += &if picture { format!("[v{i}]") } else { String::new() };
            join += &(0..sounds).map(|n| format!("[a{i}_{n}]")).collect::<String>();
        }
        let v = if picture { "[v]" } else { "" };
        let outs: String = (0..sounds).map(|n| format!("[a{n}]")).collect();
        graph.push(format!("{join}concat=n={parts}:v={}:a={sounds}{v}{outs}", picture as u8));
    } else {
        // The same names as after joining, so that everything below stays the same.
        for l in &mut graph {
            *l = l.replace("[v0]", "[v]");
            for n in 0..sounds {
                *l = l.replace(&format!("[a0_{n}]"), &format!("[a{n}]"));
            }
        }
    }
    if alone {
        separate_sounds(clip, plan, edit, &mut a, &mut graph);
    }
    if plan.format == "gif" {
        graph.push(match palette {
            None => "[v]palettegen=stats_mode=diff[gif]".into(),
            // Only the changed parts of each picture are stored.
            Some(_) => format!("[v][{parts}:v]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle[gif]"),
        });
    }
    if !graph.is_empty() {
        a.extend(args(["-filter_complex", &graph.join(";")]));
    }
    if copy_video {
        a.extend(args(["-map", "0:v:0", "-c:v", "copy"]));
    } else if plan.format == "gif" {
        a.extend(args(["-map", "[gif]"]));
    } else if video {
        a.extend(args(["-map", "[v]"]));
        a.extend(encoder_args(encoder, plan.kbps));
        a.extend(args(["-g", &(plan.shape.fps * 2).to_string(), "-pix_fmt", if encoder.starts_with("lib") { "yuv420p" } else { "nv12" }]));
    }
    for (n, out) in outputs.iter().enumerate() {
        let source = if copy_sound { format!("0:a:{}", out.unwrap_or(0)) } else { format!("[a{n}]") };
        a.extend(args(["-map", &source]));
        let name = if outputs.len() > 1 { clip.tracks[n].as_str() } else if edit.changes_sound() { "Mixed sound" } else { clip.tracks[0].as_str() };
        a.extend([format!("-metadata:s:a:{n}"), format!("handler_name={name}")]);
    }
    if !outputs.is_empty() {
        a.extend(match plan.format.as_str() {
            _ if copy_sound => args(["-c:a", "copy"]),
            "mp3" => args(["-c:a", "libmp3lame", "-b:a", "192k"]),
            "webm" => args(["-c:a", "libopus", "-b:a", &format!("{}k", plan.audio_kbps)]),
            _ => args(["-c:a", "aac", "-b:a", &format!("{}k", plan.audio_kbps)]),
        });
    }
    // Nothing about the user or the computer belongs in the file.
    a.extend(args(["-map_metadata", "-1", "-map_chapters", "-1"]));
    match plan.format.as_str() {
        "mp4" | "mov" => a.extend(args(["-movflags", "+faststart", "-f", &plan.format])),
        "mkv" => a.extend(args(["-f", "matroska"])),
        "gif" if palette.is_none() => a.extend(args(["-frames:v", "1", "-c:v", "png", "-f", "image2"])),
        other => a.extend(args(["-f", other])),
    }
    a
}

/// Builds the sound `[a0]` from tracks that have their own cuts, gaps and order.
fn separate_sounds(clip: &Clip, plan: &Plan, edit: &Edit, a: &mut Vec<String>, graph: &mut Vec<String>) {
    let same = "aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo";
    let silence = |length: f64, label: &str| format!("anullsrc=r=48000:cl=stereo,atrim=end={length:.6},{same}{label}");
    let first = clip.tracks.len() - edit.volumes.len();
    let lead = edit.parts[0].start - plan.parts[0].start;
    // Stretches of the clip that are open already, so that none is read twice.
    let mut open: Vec<(f64, f64)> = plan.parts.iter().map(|p| (p.start, p.end)).collect();
    let mut on = Vec::new();
    for (t, lane) in edit.sounds_with_lead(lead).iter().enumerate() {
        let volume = edit.volumes[t];
        if volume <= 0.0 || lane.is_empty() {
            continue;
        }
        let (mut row, mut now) = (Vec::new(), 0.0);
        for s in lane {
            if s.at - now > 0.0005 {
                let label = format!("[g{t}_{}]", row.len());
                graph.push(silence(s.at - now, &label));
                row.push(label);
            }
            let length = s.end - s.start;
            now = s.at + length;
            let i = open.iter().position(|o| *o == (s.start, s.end)).unwrap_or_else(|| {
                a.extend(args(["-ss", &format!("{:.6}", s.start), "-t", &format!("{length:.6}"), "-i", &clip.path.to_string_lossy()]));
                open.push((s.start, s.end));
                open.len() - 1
            });
            let label = format!("[g{t}_{}]", row.len());
            let fade = format!("afade=t=in:d=0.004,afade=t=out:st={:.4}:d=0.004", (length - 0.004).max(0.0));
            graph.push(format!("[{i}:a:{}]aresample=async=1:first_pts=0,apad=whole_dur={length:.6},atrim=end={length:.6},{same},{fade}{label}", first + t));
            row.push(label);
        }
        let total = plan.seconds;
        graph.push(format!("{}concat=n={}:v=0:a=1,volume={volume:.3},apad=whole_dur={total:.6},atrim=end={total:.6}[m{t}]", row.concat(), row.len()));
        on.push(format!("[m{t}]"));
    }
    graph.push(match on.len() {
        0 => silence(plan.seconds, "[a0]"),
        n => format!("{}amix=inputs={n}:normalize=0,alimiter=limit=0.97:level=0[a0]", on.concat()),
    });
}

/// Makes the file and returns its size. Tries again with fewer bits if a size limit was missed.
pub fn render(clip: &Clip, edit: &Edit, plan: &Plan, tracks: Tracks, out: &Path, t: &Ticket) -> Result<u64, String> {
    let mut plan = plan.clone();
    let encoder = match plan.codec {
        Some(c) => encoder(c).ok_or("This computer cannot make this kind of video.")?,
        None => "",
    };
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("The folder could not be created: {e}"))?;
    }
    let mut name = out.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    let draft = out.with_file_name(name);
    let remove = |e: String| {
        let _ = std::fs::remove_file(&draft);
        e
    };
    // Windows limits how long a command can be, so many cuts go into a file.
    let script = Temporary(out.with_extension("graph.part"));
    let run = |a: &mut Vec<String>, seconds: f64| {
        if let Some(i) = a.iter().position(|x| x == "-filter_complex").filter(|i| a[i + 1].len() > 6000) {
            std::fs::write(&script.0, &a[i + 1]).map_err(|e| e.to_string())?;
            a[i] = "-/filter_complex".into();
            a[i + 1] = script.0.to_string_lossy().into();
        }
        media::run(a, false, &t.cancel, |s| t.progress(s / seconds))
    };
    let mut palette = None;
    if plan.format == "gif" {
        let file = out.with_extension("palette.part");
        let mut a = command(clip, &plan, edit, encoder, tracks, None);
        a.push(file.to_string_lossy().into());
        t.step("Choosing colours");
        run(&mut a, plan.seconds).inspect_err(|_| drop(std::fs::remove_file(&file)))?;
        palette = Some(Temporary(file));
    }
    for round in 0..4 {
        let mut a = command(clip, &plan, edit, encoder, tracks, palette.as_ref().map(|p| p.0.as_path()));
        a.push(draft.to_string_lossy().into());
        if round > 0 {
            t.step("Making it smaller");
        }
        run(&mut a, plan.seconds).map_err(&remove)?;
        let size = draft.metadata().map_err(|e| remove(e.to_string()))?.len();
        match plan.limit {
            Some(limit) if size > limit && plan.format == "gif" => {
                // Small pictures need a little more per pixel.
                plan.shape = scale(plan.shape, (limit as f64 / size as f64 * 0.88).sqrt());
            }
            Some(limit) if size > limit => {
                plan.kbps = (plan.kbps as f64 * limit as f64 / size as f64 * 0.95) as u32;
                plan.shape = fit(plan.shape, shape_for(plan.kbps, plan.shape).height, plan.shape.fps);
            }
            _ => {
                std::fs::rename(&draft, out).map_err(|e| remove(e.to_string()))?;
                return Ok(size);
            }
        }
    }
    Err(remove("It could not be made small enough. Try a shorter part.".into()))
}

/// A file that disappears when it is no longer needed.
pub struct Temporary(pub PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn megabytes(bytes: u64) -> String {
    match bytes as f64 / 1e6 {
        m if m < 10.0 => format!("{m:.1} MB"),
        m if m < 1000.0 => format!("{m:.0} MB"),
        m => format!("{:.1} GB", m / 1000.0),
    }
}

pub fn outcome(path: PathBuf, size: u64) -> Outcome {
    Outcome { path: Some(path), url: None, note: megabytes(size) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(seconds: f64, width: u32, height: u32, fps: f64, mbit: f64, tracks: &[&str]) -> Clip {
        Clip {
            id: 1,
            path: "C:/Clips/a.mp4".into(),
            title: String::new(),
            game: "Game".into(),
            made: 0,
            seconds,
            bytes: (seconds * mbit * 1e6 / 8.0) as u64,
            width,
            height,
            fps,
            tracks: tracks.iter().map(|s| s.to_string()).collect(),
            favourite: false,
            edit: None,
        }
    }

    fn keys(seconds: f64) -> Vec<f64> {
        (0..seconds as usize).map(|i| i as f64).collect()
    }

    fn whole(c: &Clip) -> Edit {
        Edit::default().tidy(c.seconds, c.tracks.len())
    }

    #[test]
    fn a_target_size_leaves_room_for_sound_and_lowers_the_picture_when_needed() {
        for (seconds, height, fps) in [(12.0, 1080, 60), (15.0, 720, 60), (30.0, 1080, 30), (60.0, 720, 30), (150.0, 540, 30), (400.0, 360, 30)] {
            let c = clip(seconds, 1920, 1080, 60.0, 30.0, &["Game"]);
            let p = plan(&c, &keys(seconds), &whole(&c), &Preset::Discord { mb: 20.0 }).unwrap();
            assert_eq!((p.shape.height, p.shape.fps), (height, fps), "{seconds} s at {} kbit/s", p.kbps);
            let bits = (p.kbps + p.audio_kbps) as f64 * 1000.0 * seconds;
            assert!(bits / 8.0 < 19.5e6 && bits / 8.0 > 17.0e6, "{seconds} s would become {:.1} MB", bits / 8e6);
            assert!(p.size <= p.limit.unwrap());
        }
        // Never bigger than the recording, and never enlarged.
        let c = clip(5.0, 1280, 720, 30.0, 11.0, &["Game"]);
        let p = plan(&c, &keys(5.0), &whole(&c), &Preset::Discord { mb: 20.0 }).unwrap();
        assert!(p.kbps <= 11_000 && p.shape == Shape { width: 1280, height: 720, fps: 30 });
        // Too long to look like anything.
        let c = clip(3600.0, 1280, 720, 30.0, 11.0, &["Game"]);
        assert!(plan(&c, &keys(5.0), &whole(&c), &Preset::Discord { mb: 20.0 }).unwrap_err().contains("minutes"));
    }

    #[test]
    fn lossless_cuts_start_at_the_keyframe_before() {
        let c = clip(30.0, 1280, 720, 60.0, 18.0, &["Game"]);
        let cut = |start: f64, exact: bool| {
            let e = Edit { parts: vec![Part { start, end: 20.0 }], ..Default::default() }.tidy(30.0, 1);
            plan(&c, &keys(30.0), &e, &Preset::Original { exact }).unwrap()
        };
        let p = cut(7.4, false);
        assert_eq!((p.codec, p.parts[0].start, p.seconds), (None, 7.0, 13.0));
        let p = cut(7.4, true);
        assert_eq!((p.codec, p.parts[0].start), (Some(Codec::H264), 7.4));
        assert_eq!(cut(7.0, true).codec, None, "nothing to gain from encoding again");
        assert_eq!(cut(0.0, true).codec, None);
    }

    #[test]
    fn edits_that_change_the_picture_are_encoded_again() {
        let c = clip(30.0, 1280, 720, 60.0, 18.0, &["Game"]);
        let two = Edit { parts: vec![Part { start: 20.0, end: 25.0 }, Part { start: 1.0, end: 3.0 }], ..Default::default() }.tidy(30.0, 1);
        let p = plan(&c, &keys(30.0), &two, &Preset::Original { exact: false }).unwrap();
        assert_eq!((p.codec, p.seconds, p.parts[0].start), (Some(Codec::H264), 7.0, 20.0));
        let p = plan(&c, &keys(30.0), &whole(&c), &Preset::Vertical).unwrap();
        assert_eq!((p.shape.width, p.shape.height), (720, 1280));
        let k = p.crop.unwrap();
        assert!((k.w * 1280.0 - 405.0).abs() < 1.0 && k.h == 1.0 && (k.x - (1.0 - k.w) / 2.0).abs() < 1e-9);
    }

    #[test]
    fn volumes_mix_the_separate_tracks_but_never_the_mix_itself() {
        let c = clip(10.0, 1280, 720, 60.0, 18.0, &["Everything", "Game", "Microphone"]);
        let e = Edit { volumes: vec![0.5, 0.0], ..Default::default() }.tidy(10.0, 3);
        let p = plan(&c, &keys(10.0), &e, &Preset::Original { exact: false }).unwrap();
        let a = command(&c, &p, &e, "", Tracks::All, None).join(" ");
        assert!(a.contains("[0:a:1]") && a.contains("volume=0.500") && !a.contains("[0:a:0]") && !a.contains("[0:a:2]"), "{a}");
        assert!(a.contains("-c:v copy"), "the picture stays untouched: {a}");
        // Untouched sound is copied, and a new clip keeps every track for the next edit.
        let a = command(&c, &p, &whole(&c), "", Tracks::All, None).join(" ");
        assert!(a.contains("-c:a copy") && a.contains("0:a:2"), "{a}");
        assert!(!command(&c, &p, &whole(&c), "", Tracks::One, None).join(" ").contains("0:a:1"), "shared files hold one track");
    }
}
