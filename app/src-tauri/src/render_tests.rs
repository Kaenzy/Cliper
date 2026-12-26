//! Runs real exports and looks at every frame and every beep of what comes out.
//!
//! The test clip carries its own ruler: brightness counts frames, colour tells the position in the
//! picture, and a short beep marks every full second.

use crate::edit::{Crop, Edit, Part, Sound as Stretch};
use crate::export::{encoder, plan, render, Codec, Plan, Preset, Quality, Tracks};
use crate::jobs::Ticket;
use crate::library::{Clip, Library};
use crate::media::{self, args};
use cliper_engine::mp4;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::OnceLock;

const FPS: f64 = 60.0;
const RATE: f64 = 48000.0;
/// Brightness starts over after this many frames.
const MARKS: i32 = 64;

fn ffmpeg(a: &[String]) {
    media::run(a, false, &AtomicBool::new(false), |_| {}).unwrap();
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("cliper-render-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Six seconds with three tracks. Keyframes sit at odd times such as 0.8333… seconds on purpose.
fn source() -> (Clip, Vec<f64>) {
    static MADE: OnceLock<PathBuf> = OnceLock::new();
    let path = MADE.get_or_init(|| {
        let path = folder("source").join("clip.mp4");
        let graph = "color=black:s=16x9:r=60:d=6,format=yuv444p,geq=lum='22+mod(N,64)*3':cb='64+X*8':cr='64+Y*14',scale=640:360:flags=neighbor,format=nv12[v];\
            aevalsrc='0.5*sin(2*PI*1000*t)*lt(mod(t,1),0.05)|0.5*sin(2*PI*1000*t)*lt(mod(t,1),0.05)':s=48000:c=stereo:d=6,asplit[g][g2];\
            aevalsrc='0.2*sin(2*PI*300*t)|0.2*sin(2*PI*300*t)':s=48000:c=stereo:d=6,asplit[m][m2];[g2][m2]amix=normalize=0[mix]";
        let mut a = args(["-filter_complex", graph, "-map", "[v]", "-map", "[mix]", "-map", "[g]", "-map", "[m]", "-c:v"]);
        a.extend(args([encoder(Codec::H264).unwrap().trim_end_matches(":software"), "-b:v", "3M", "-g", "50", "-bf", "0", "-force_key_frames", "expr:eq(mod(n,50),0)"]));
        a.extend(args(["-c:a", "aac", "-metadata:s:a:0", "handler_name=Everything", "-metadata:s:a:1", "handler_name=Game", "-metadata:s:a:2", "handler_name=Microphone"]));
        a.push(path.to_string_lossy().into());
        ffmpeg(&a);
        path
    });
    let info = mp4::probe(path).unwrap();
    assert!((info.keyframes[1] - 50.0 / FPS).abs() < 0.001, "keyframes at {:?}", info.keyframes);
    (clip(path), info.keyframes)
}

fn clip(path: &Path) -> Clip {
    let i = mp4::probe(path).unwrap();
    Clip {
        id: 1,
        path: path.into(),
        title: String::new(),
        game: "Test".into(),
        made: 0,
        seconds: i.seconds,
        bytes: path.metadata().unwrap().len(),
        width: i.width,
        height: i.height,
        fps: i.fps,
        tracks: i.audio,
        favourite: false,
        edit: None,
    }
}

fn make(dir: &Path, name: &str, edit: Edit, preset: Preset, tracks: Tracks) -> (PathBuf, Plan) {
    let (c, keys) = source();
    let edit = edit.tidy(c.seconds, c.tracks.len());
    let p = plan(&c, &keys, &edit, &preset).unwrap();
    let out = dir.join(format!("{name}.{}", p.format));
    let size = render(&c, &edit, &p, tracks, &out, &Ticket::for_test()).unwrap();
    assert_eq!(size, out.metadata().unwrap().len());
    let left: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "part")).collect();
    assert!(left.is_empty(), "drafts stayed behind");
    (out, p)
}

/// Frame number (repeating) and average colour for every 60th of a second.
fn frames(file: &Path) -> Vec<(i32, f64, f64)> {
    let raw = file.with_extension("frames");
    ffmpeg(&args(["-i", &file.to_string_lossy(), "-an", "-vf", "fps=60:start_time=0,scale=1:1:flags=area,format=yuv444p", "-f", "rawvideo", &raw.to_string_lossy()]));
    let b = std::fs::read(&raw).unwrap();
    b.chunks(3).map(|p| (((p[0] as f64 - 22.0) / 3.0).round() as i32, p[1] as f64, p[2] as f64)).collect()
}

struct Sound(Vec<f64>);

impl Sound {
    fn of(file: &Path, track: usize) -> Sound {
        let raw = file.with_extension(format!("sound{track}"));
        ffmpeg(&args(["-i", &file.to_string_lossy(), "-map", &format!("0:a:{track}"), "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-ar", "48000", "-f", "s16le", &raw.to_string_lossy()]));
        Sound(std::fs::read(&raw).unwrap().chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f64 / 32768.0).collect())
    }

    /// How loud a tone is during a stretch of time.
    fn level(&self, hertz: f64, from: f64, to: f64) -> f64 {
        let (a, b) = ((from.max(0.0) * RATE) as usize, ((to * RATE) as usize).min(self.0.len()));
        if b <= a {
            return 0.0;
        }
        let (mut re, mut im) = (0.0, 0.0);
        for (i, s) in self.0[a..b].iter().enumerate() {
            let w = std::f64::consts::TAU * hertz * i as f64 / RATE;
            re += s * w.cos();
            im += s * w.sin();
        }
        2.0 * (re * re + im * im).sqrt() / (b - a) as f64
    }

    fn seconds(&self) -> f64 {
        self.0.len() as f64 / RATE
    }
}

/// The frames must come from the wanted parts, one after another, without gaps or repeats.
fn expect_frames(got: &[(i32, f64, f64)], parts: &[(f64, f64)], what: &str) {
    let want: Vec<i32> = parts.iter().flat_map(|(a, b)| (a * FPS).round() as i32..(b * FPS).round() as i32).map(|n| n % MARKS).collect();
    assert!((got.len() as i32 - want.len() as i32).abs() <= 1, "{what}: {} frames instead of {}", got.len(), want.len());
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        assert!(g.0 == *w, "{what}: frame {i} shows {} instead of {w}", g.0);
    }
}

/// Wherever the picture shows a full second, the beep must be heard, and only there.
fn expect_sync(got: &[(i32, f64, f64)], s: &Sound, parts: &[(f64, f64)], what: &str) {
    let mut before = 0.0;
    let mut beeps = 0;
    for (a, b) in parts {
        for second in 0..6 {
            let t = second as f64;
            if t < *a || t + 0.06 > *b {
                continue;
            }
            let at = before + t - a;
            assert_eq!(got[(at * FPS).round() as usize].0, second * 60 % MARKS, "{what}: picture at {at:.2}");
            let (on, early, late) = (s.level(1000.0, at + 0.005, at + 0.045), s.level(1000.0, at - 0.05, at - 0.012), s.level(1000.0, at + 0.07, at + 0.2));
            assert!(on > 0.3 && late < 0.05 && (at < 0.05 || early < 0.05), "{what}: beep at {at:.2} s is {on:.2}, before {early:.2}, after {late:.2}");
            beeps += 1;
        }
        before += b - a;
    }
    assert!(beeps > 0, "{what}: nothing was compared");
    assert!((s.seconds() - before).abs() < 0.06, "{what}: {:.3} s of sound for {before:.3} s", s.seconds());
}

fn part(start: f64, end: f64) -> Part {
    Part { start, end }
}

fn streams(file: &Path) -> String {
    let probe = media::ffmpeg().with_file_name("ffprobe.exe");
    let o = Command::new(probe).args(["-v", "error", "-show_entries", "stream=codec_name,width,height,avg_frame_rate", "-of", "csv=p=0"]).arg(file).output().unwrap();
    String::from_utf8_lossy(&o.stdout).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn lossless_cuts_start_at_the_keyframe_and_stay_in_sync() {
    let dir = folder("lossless");
    let (_, keys) = source();
    // Just before, at and after keyframes, whose times cannot be written down exactly.
    for (i, start) in [0.0, 0.9, keys[1], keys[2], 2.4, keys[4], 3.3].into_iter().enumerate() {
        let from = keys.iter().copied().rfind(|k| *k <= start + 0.002).unwrap();
        let what = format!("cut at {start:.4}");
        let (out, p) = make(&dir, &format!("cut{i}"), Edit { parts: vec![part(start, 5.5)], ..Default::default() }, Preset::Original { exact: false }, Tracks::All);
        assert!(p.codec.is_none());
        let f = frames(&out);
        expect_frames(&f, &[(from, 5.5)], &what);
        expect_sync(&f, &Sound::of(&out, 1), &[(from, 5.5)], &what);
        let info = mp4::probe(&out).unwrap();
        assert_eq!(info.audio, ["Everything", "Game", "Microphone"], "a new clip keeps its tracks");
        assert!((info.seconds - (5.5 - from)).abs() < 0.03, "{what}: {} seconds", info.seconds);
    }
}

#[test]
fn exact_cuts_and_moved_pieces_play_as_arranged() {
    let dir = folder("pieces");
    let one = [(1.35, 4.9)];
    let (out, p) = make(&dir, "exact", Edit { parts: vec![part(1.35, 4.9)], ..Default::default() }, Preset::Original { exact: true }, Tracks::All);
    assert_eq!(p.codec, Some(Codec::H264));
    let f = frames(&out);
    expect_frames(&f, &one, "exact cut");
    expect_sync(&f, &Sound::of(&out, 1), &one, "exact cut");
    assert_eq!(mp4::probe(&out).unwrap().audio.len(), 3);

    let three = [(3.5, 5.25), (0.4, 1.6), (2.0, 2.5)];
    let edit = Edit { parts: three.iter().map(|(a, b)| part(*a, *b)).collect(), ..Default::default() };
    let (out, _) = make(&dir, "moved", edit, Preset::Original { exact: false }, Tracks::One);
    let f = frames(&out);
    expect_frames(&f, &three, "moved pieces");
    expect_sync(&f, &Sound::of(&out, 0), &three, "moved pieces");
    assert_eq!(mp4::probe(&out).unwrap().audio, ["Everything"], "shared files hold one track");
}

#[test]
fn volumes_change_only_their_own_track() {
    let dir = folder("volumes");
    let make = |name: &str, volumes: [f64; 2], parts: Vec<Part>| {
        let (out, _) = make(&dir, name, Edit { volumes: volumes.to_vec(), parts, ..Default::default() }, Preset::Original { exact: false }, Tracks::All);
        assert_eq!(mp4::probe(&out).unwrap().audio.len(), 1);
        let f = frames(&out);
        (Sound::of(&out, 0), f)
    };
    let near = |a: f64, b: f64, what: &str| assert!((a - b).abs() < 0.03, "{what}: {a:.3} instead of {b}");
    let (s, f) = make("mic-off", [1.0, 0.0], vec![]);
    near(s.level(1000.0, 2.005, 2.045), 0.5, "game stays");
    near(s.level(300.0, 2.3, 2.8), 0.0, "microphone is silent");
    expect_sync(&f, &s, &[(0.0, 6.0)], "microphone off");
    let (s, _) = make("game-half", [0.5, 2.0], vec![]);
    near(s.level(1000.0, 2.005, 2.045), 0.25, "game at half volume");
    near(s.level(300.0, 2.3, 2.8), 0.4, "microphone twice as loud");
    let (s, f) = make("both-off", [0.0, 0.0], vec![part(1.0, 3.0), part(4.0, 5.0)]);
    near(s.level(1000.0, 0.005, 0.045) + s.level(300.0, 0.5, 1.5), 0.0, "everything off");
    expect_frames(&f, &[(1.0, 3.0), (4.0, 5.0)], "everything off");
}

fn sound(start: f64, end: f64, at: f64) -> Stretch {
    Stretch { start, end, at }
}

#[test]
fn tracks_can_be_cut_on_their_own() {
    let dir = folder("alone");
    let quiet = |s: &Sound, hertz: f64, from: f64, to: f64, what: &str| assert!(s.level(hertz, from, to) < 0.02, "{what}: {:.3}", s.level(hertz, from, to));
    let hum = |s: &Sound, from: f64, to: f64, what: &str| assert!((s.level(300.0, from, to) - 0.2).abs() < 0.03, "{what}: {:.3}", s.level(300.0, from, to));

    // The microphone falls silent from 2.5 to 4 s. The picture and the game stay untouched and lossless.
    let edit = Edit { sounds: vec![vec![sound(0.0, 6.0, 0.0)], vec![sound(0.0, 2.5, 0.0), sound(4.0, 6.0, 4.0)]], ..Default::default() };
    let (out, p) = make(&dir, "gap", edit, Preset::Original { exact: false }, Tracks::One);
    assert!(p.codec.is_none(), "the picture is copied");
    let (f, s) = (frames(&out), Sound::of(&out, 0));
    expect_frames(&f, &[(0.0, 6.0)], "gap");
    expect_sync(&f, &s, &[(0.0, 6.0)], "gap");
    hum(&s, 1.2, 1.9, "before the gap");
    quiet(&s, 300.0, 2.55, 2.95, "in the gap");
    quiet(&s, 300.0, 3.2, 3.95, "in the gap");
    hum(&s, 4.2, 4.9, "after the gap");

    // A lossless cut begins earlier than wanted. Everything has to move along.
    let edit = Edit { parts: vec![part(2.0, 6.0)], sounds: vec![vec![sound(2.0, 6.0, 0.0)], vec![sound(3.5, 6.0, 1.5)]], ..Default::default() };
    let (out, p) = make(&dir, "lead", edit, Preset::Original { exact: false }, Tracks::One);
    let from = p.parts[0].start;
    assert!(p.codec.is_none() && from < 1.9);
    let (f, s) = (frames(&out), Sound::of(&out, 0));
    expect_frames(&f, &[(from, 6.0)], "lead");
    expect_sync(&f, &s, &[(from, 6.0)], "lead");
    quiet(&s, 300.0, 2.1 - from, 3.45 - from, "still silent");
    hum(&s, 3.55 - from, 3.95 - from, "speaks again");

    // Moved pictures, a game sound that ignores it, and a microphone piece in another place.
    let parts = [(4.0, 6.0), (0.5, 2.5)];
    let edit = Edit { parts: parts.iter().map(|(a, b)| part(*a, *b)).collect(), sounds: vec![vec![sound(1.0, 5.0, 0.0)], vec![sound(3.0, 3.5, 2.2)]], ..Default::default() };
    for (name, preset) in [("moved", Preset::Original { exact: false }), ("moved-mp3", Preset::Audio)] {
        let (out, _) = make(&dir, name, edit.clone(), preset.clone(), Tracks::One);
        let s = Sound::of(&out, 0);
        if preset != Preset::Audio {
            expect_frames(&frames(&out), &parts, name);
        }
        for t in 0..4 {
            let t = t as f64;
            assert!(s.level(1000.0, t + 0.01, t + 0.045) > 0.3, "{name}: no beep at {t}");
            quiet(&s, 1000.0, t + 0.1, t + 0.9, name);
        }
        quiet(&s, 300.0, 1.2, 1.9, name);
        hum(&s, 2.25, 2.65, name);
        quiet(&s, 300.0, 2.75, 2.95, name);
        assert!((s.seconds() - 4.0).abs() < 0.08, "{name}: {} s", s.seconds());
    }
}

#[test]
fn very_many_cuts_still_export() {
    let dir = folder("many");
    // Every other tenth of a second of the microphone is silent, and the picture jumps thirty times.
    let mic = (0..30).map(|i| sound(i as f64 * 0.2, i as f64 * 0.2 + 0.1, i as f64 * 0.2)).collect();
    let parts = (0..30).map(|i| part((29 - i) as f64 * 0.2, (30 - i) as f64 * 0.2)).collect();
    let (out, _) = make(&dir, "many", Edit { parts, sounds: vec![vec![sound(0.0, 6.0, 0.0)], mic], ..Default::default() }, Preset::Small, Tracks::One);
    let s = Sound::of(&out, 0);
    for t in [0.2, 2.4, 5.6] {
        assert!(s.level(300.0, t + 0.02, t + 0.08) > 0.15 && s.level(300.0, t + 0.12, t + 0.18) < 0.03, "at {t}: {:.3}, {:.3}", s.level(300.0, t + 0.02, t + 0.08), s.level(300.0, t + 0.12, t + 0.18));
    }
    assert!((s.seconds() - 6.0).abs() < 0.08);
}

#[test]
fn a_gif_can_be_made_to_fit() {
    let dir = folder("gif-size");
    let (out, normal) = make(&dir, "normal", Edit::default(), Preset::Gif { mb: None }, Tracks::One);
    let size = out.metadata().unwrap().len();
    let (_, same) = make(&dir, "roomy", Edit::default(), Preset::Gif { mb: Some(20.0) }, Tracks::One);
    assert_eq!(same.shape, normal.shape, "a short one is not made worse");
    let limit = size / 3;
    let (out, p) = make(&dir, "tight", Edit::default(), Preset::Gif { mb: Some(limit as f64 / 1e6) }, Tracks::One);
    let fits = out.metadata().unwrap().len();
    assert!(fits <= limit && fits > limit / 5, "{fits} of {limit} bytes, normal is {size}, planned {:?}", p.shape);
}

#[test]
fn crops_keep_the_chosen_area() {
    let dir = folder("crop");
    // Columns 8 to 11 and rows 3 to 5 of the 16 x 9 colour grid.
    let crop = Crop { x: 0.5, y: 1.0 / 3.0, w: 0.25, h: 1.0 / 3.0 };
    let (out, p) = make(&dir, "crop", Edit { crop: Some(crop), parts: vec![part(1.0, 2.0)], ..Default::default() }, Preset::Original { exact: false }, Tracks::One);
    assert_eq!((p.shape.width, p.shape.height), (160, 120));
    let f = frames(&out);
    expect_frames(&f, &[(1.0, 2.0)], "crop");
    let (u, v) = (64.0 + 9.5 * 8.0, 64.0 + 4.0 * 14.0);
    assert!((f[10].1 - u).abs() < 3.0 && (f[10].2 - v).abs() < 3.0, "wrong area: {:?} instead of {u} {v}", f[10]);
    // The vertical format takes the middle.
    let (out, _) = make(&dir, "vertical", Edit::default(), Preset::Vertical, Tracks::One);
    let f = frames(&out);
    assert!((f[10].1 - (64.0 + 7.5 * 8.0)).abs() < 3.0, "not centred: {:?}", f[10]);
    assert_eq!(streams(&out), "h264,720,1280,60/1 aac,0/0");
}

#[test]
fn every_format_opens_with_the_promised_shape() {
    let dir = folder("formats");
    let advanced = |format: &str, codec, height, fps, mb| Preset::Advanced { format: format.into(), codec, height, fps, quality: Quality::Medium, mb };
    let some = |start, end| Edit { parts: vec![part(start, end)], ..Default::default() };
    let mut list = vec![
        ("discord", some(0.0, 6.0), Preset::Discord { mb: 1.0 }, "h264,640,360,30/1 aac,0/0"),
        ("small", some(1.0, 3.0), Preset::Small, "h264,640,360,30/1 aac,0/0"),
        ("gif", some(1.0, 2.0), Preset::Gif { mb: None }, "gif,480,270,"),
        ("audio", some(1.0, 3.0), Preset::Audio, "mp3,0/0"),
        ("mkv", some(1.0, 2.0), advanced("mkv", Codec::H264, Some(180), None, None), "h264,320,180,60/1 aac,0/0"),
        ("mov", some(1.0, 2.0), advanced("mov", Codec::H264, None, Some(30), None), "h264,640,360,30/1 aac,0/0"),
        ("webm", some(1.0, 2.0), advanced("webm", Codec::H264, None, Some(30), Some(1.0)), "vp9,640,360,30/1 opus,0/0"),
    ];
    for (codec, name) in [(Codec::Hevc, "hevc"), (Codec::Av1, "av1")] {
        if encoder(codec).is_some() {
            list.push((name, some(1.0, 2.0), advanced("mp4", codec, None, None, None), if name == "hevc" { "hevc,640,360,60/1 aac,0/0" } else { "av1,640,360,60/1 aac,0/0" }));
        }
    }
    std::thread::scope(|s| {
        for (name, edit, preset, want) in list {
            let dir = dir.join(name);
            s.spawn(move || {
                std::fs::create_dir_all(&dir).unwrap();
                let (out, p) = make(&dir, name, edit, preset, Tracks::One);
                assert!(streams(&out).starts_with(want), "{name}: {} instead of {want}", streams(&out));
                assert!(p.limit.is_none_or(|l| out.metadata().unwrap().len() <= l), "{name} is too big");
                let parts = [(p.parts[0].start, p.parts[0].end)];
                if p.audio_kbps > 0 {
                    let sound = Sound::of(&out, 0);
                    assert!((sound.seconds() - p.seconds).abs() < 0.08, "{name}: {} s of sound", sound.seconds());
                }
                if p.shape.fps == 60 && name != "audio" {
                    expect_frames(&frames(&out), &parts, name);
                }
            });
        }
    });
}

#[test]
fn pictures_films_and_waves_are_made() {
    let dir = folder("pictures");
    let library = Library::open(&dir.join("library.db"), &dir.join("pictures")).unwrap();
    let (c, keys) = source();
    media::pictures(&library, &c).unwrap();
    assert_eq!(streams(&library.picture(1, "thumb.jpg")), "mjpeg,640,360,25/1");
    assert_eq!(streams(&library.picture(1, "strip.jpg")), "mjpeg,3840,180,25/1");
    let f = media::film(&library, &c, keys.len()).unwrap();
    assert_eq!((f.count, f.columns, f.width, f.height), (8, 10, 160, 90));
    assert_eq!(streams(&f.path), "mjpeg,1600,90,25/1");
    let w = media::waves(&library, &c).unwrap();
    assert_eq!((w.len(), streams(&w[1])), (3, "png,2400,96,25/1".to_string()));
}
