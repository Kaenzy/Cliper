//! Tests with real files and real devices.
//!
//! `cargo test --release` runs the offline ones. The rest needs a screen and a sound device, shows
//! a small flashing window and plays a quiet tick: `cargo test --release -- --ignored`.
//! They use the FFmpeg from `vendor` to look at the results with a second pair of eyes.

use cliper_engine::audio::{AacEncoder, AudioSettings, MicChoice, Sound};
use cliper_engine::clock::{self, SECOND};
use cliper_engine::engine::{Config, Engine, Target, LEVELS};
use cliper_engine::ring::{Ring, StreamConfig};
use cliper_engine::route::Route;
use cliper_engine::{encoder, gpu, mp4, sysinfo, ComGuard};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Arc};
use std::time::Duration;

const RATE: usize = 48_000;

fn ffmpeg() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/ffmpeg-lgpl");
    let dir = std::fs::read_dir(&root).expect("vendor/ffmpeg-lgpl is missing").next().unwrap().unwrap();
    dir.path().join("bin/ffmpeg.exe")
}

fn decode(file: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new(ffmpeg()).args(["-v", "error", "-i"]).arg(file).args(args).arg("-").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// One audio track as mono samples, starting at the clip's time zero.
fn sound(file: &Path, track: usize) -> Vec<f32> {
    let map = format!("0:a:{track}");
    let raw = decode(file, &["-map", &map, "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-ar", "48000", "-f", "s16le"]);
    raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32).collect()
}

/// A repeatable burst of noise. Its shape is unique, so it can be found under other sounds.
fn burst(n: usize) -> Vec<f32> {
    let mut x = 0x2545_F491u32;
    let mut noise = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as f32 / u32::MAX as f32 * 2.0 - 1.0
    };
    // Smoothed, because the encoder drops the highest frequencies.
    let raw: Vec<f32> = (0..n + 4).map(|_| noise()).collect();
    raw.windows(5).map(|w| w.iter().sum::<f32>() / 3.0).collect()
}

/// Where `needle` fits best within `hay[from..to]`, and how clearly it stands out.
fn find(hay: &[f32], needle: &[f32], from: usize, to: usize) -> (usize, f32) {
    let score = |at: usize| hay[at..].iter().zip(needle).map(|(a, b)| a * b).sum::<f32>();
    let to = to.min(hay.len().saturating_sub(needle.len()));
    let scores: Vec<f32> = (from..to).map(score).collect();
    let best = (0..scores.len()).max_by(|a, b| scores[*a].total_cmp(&scores[*b])).unwrap();
    let rms = (scores.iter().map(|s| s * s).sum::<f32>() / scores.len() as f32).sqrt();
    (from + best, scores[best] / rms.max(1e-9))
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("cliper-tests");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// Encoded sound must come out of the file at exactly the time it went in.
#[test]
fn aac_delay_is_compensated() {
    let _com = ComGuard::new().unwrap();
    let mark = burst(480);
    let at = 24_000 + 137;
    let mut pcm = vec![0i16; RATE * 2 * 2 + 4096];
    for (i, v) in mark.iter().enumerate() {
        pcm[(at + i) * 2] = (v * 9000.0) as i16;
        pcm[(at + i) * 2 + 1] = pcm[(at + i) * 2];
    }
    let config = Arc::new(StreamConfig { width: 64, height: 64, fps: 60, sps: vec![0x67, 100, 0, 32], pps: vec![0x68, 0xEE], audio: vec!["Sound".into()] });
    let mut ring = Ring::new(60 * SECOND, usize::MAX);
    let mut enc = AacEncoder::new(160).unwrap();
    for f in 0..120i64 {
        ring.push_video(&config, &[0, 0, 0, 1, 0x65], f * SECOND / 60, f % 60 == 0);
        for b in (f * 800 + 1023) / 1024..((f + 1) * 800 + 1023) / 1024 {
            let block = &pcm[b as usize * 2048..(b as usize + 1) * 2048];
            enc.encode(block, b * 1024 * SECOND / RATE as i64, |data, pts| ring.push_audio(1, data, pts)).unwrap();
        }
    }
    let file = temp("aac.mp4");
    mp4::write_clip(&file, &ring.snapshot(0), i64::MAX).unwrap();
    let (found, clarity) = find(&sound(&file, 0), &mark, 0, RATE * 2);
    println!("sound put in at {at}, came out at {found} (clarity {clarity:.0})");
    assert!((found as i64 - at as i64).abs() <= 48, "off by {} samples", found as i64 - at as i64);
}

fn config(level: usize, sound: Sound) -> Config {
    Config {
        level: LEVELS[level],
        buffer_secs: 120,
        ram_budget: 128 << 20,
        spill_dir: std::env::temp_dir().join("cliper-tests"),
        audio: AudioSettings { sound, mic: MicChoice::Off, mic_gain: 1.0 },
        allow_software: true,
        force_software: std::env::var("CLIPER_TEST").is_ok_and(|v| v == "software"),
        route: std::env::var("CLIPER_TEST").is_ok_and(|v| v == "wgc").then_some(Route::Screen),
        constant_load: false,
    }
}

fn save(e: &Engine, secs: u32, file: &Path) -> mp4::Written {
    let (tx, rx) = mpsc::channel();
    e.save(secs, file.to_path_buf(), move |r| tx.send(r).unwrap());
    rx.recv().unwrap().unwrap()
}

/// Picture and sound of a clip must fit together, and colours must survive.
#[test]
#[ignore = "needs a screen and a sound device"]
fn picture_and_sound_match() {
    sysinfo::use_real_pixels();
    let _com = ComGuard::new().unwrap();
    let secs: u64 = std::env::var("CLIPER_TEST_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
    let monitor = gpu::monitors().unwrap().into_iter().find(|m| m.primary).unwrap();
    let (mw, mh) = monitor.size();
    let beacon = beacon::start(monitor.rect.left, monitor.rect.top);
    let engine = Engine::start(config(1, Sound::Separate(std::process::id())), Target::default()).unwrap();
    std::thread::sleep(Duration::from_secs(secs + 2));
    let file = temp("sync.mp4");
    let clip = save(&engine, secs as u32, &file);
    let events = beacon.stop();
    let status = engine.status();
    println!("{status:?}\n{:?}", engine.stats());
    drop(engine);
    let forced = std::env::var("CLIPER_TEST").is_ok_and(|v| v == "software");
    let has_encoder = !encoder::choices(&gpu::Gpu::new(&monitor.adapter).unwrap(), false).is_empty();
    assert_eq!(status.hardware, has_encoder && !forced, "a working hardware encoder must be used");

    // Brightness of the flashing half, 480 times per second.
    let (w, h) = (beacon::W as f64 / mw as f64, beacon::H as f64 / mh as f64);
    let area = |x: f64, y: f64, w: f64, h: f64| format!("crop=iw*{w}:ih*{h}:iw*{x}:ih*{y}");
    let gray = decode(&file, &["-vf", &format!("{},scale=1:1:flags=area,format=gray,fps=480", area(w * 0.1, h * 0.2, w * 0.3, h * 0.6)), "-f", "rawvideo"]);
    let flashes: Vec<f64> = (1..gray.len()).filter(|i| gray[*i] > 128 && gray[i - 1] <= 128).map(|i| i as f64 / 480.0).collect();
    assert!(flashes.len() >= secs as usize - 1, "found only {} flashes in {:.1} s", flashes.len(), clip.seconds);

    let mark = burst(beacon::TICK);
    let mut worst = 0f64;
    for (track, name) in [(0, "Everything"), (1, "Game")] {
        let pcm = sound(&file, track);
        let mut errors = Vec::new();
        for (i, flash) in flashes.iter().enumerate() {
            // The same event, counted from the end, as the test window saw it.
            let Some(e) = events.len().checked_sub(flashes.len() - i).and_then(|k| events.get(k)) else { continue };
            let (from, to) = ((flash - 0.2).max(0.0), flash + 0.3);
            let (at, clarity) = find(&pcm, &mark, (from * RATE as f64) as usize, (to * RATE as f64) as usize);
            if clarity > 6.0 {
                errors.push((at as f64 / RATE as f64 - flash) * 1000.0 - (e.mixed - e.seen) as f64 / 10_000.0);
            }
        }
        let mean = errors.iter().sum::<f64>() / errors.len().max(1) as f64;
        println!("{name}: sound is off by {mean:+.1} ms on average, first {:+.1}, last {:+.1} ({} ticks)", errors[0], errors[errors.len() - 1], errors.len());
        println!("    all: {errors:.0?}");
        assert!(errors.len() >= secs as usize - 2, "the tick was only heard {} times", errors.len());
        worst = errors.iter().fold(worst, |w, e| w.max(e.abs()));
    }
    assert!(worst < 40.0, "sound and picture are {worst:.0} ms apart");

    // The other half shows six known colours.
    for (i, want) in beacon::COLOURS.iter().enumerate() {
        let (x, y) = (w * (0.5 + (i % 3) as f64 / 6.0 + 0.04), h * ((i / 3) as f64 / 2.0 + 0.12));
        let v = format!("{},scale=1:1:flags=area,format=rgb24", area(x, y, w * 0.08, h * 0.25));
        let got = decode(&file, &["-vf", &v, "-frames:v", "1", "-f", "rawvideo"]);
        println!("colour {want:?} became {got:?}");
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(*b) <= 8), "{want:?} became {got:?}");
    }
}

/// With "only the game", nothing another program plays may end up in the clip.
///
/// The test tones are too low and too quiet for human ears, but a clip keeps them.
#[test]
#[ignore = "needs a screen and a sound device"]
fn only_the_game_is_heard() {
    let _com = ComGuard::new().unwrap();
    // Two helper programs hum at different pitches: one is the game, the other is "Discord".
    let hum = |hertz: f64| {
        let tone = temp(&format!("tone-{hertz}.wav"));
        let filter = format!("sine=frequency={hertz}:duration=30:sample_rate=48000,volume=0.024");
        assert!(Command::new(ffmpeg()).args(["-v", "error", "-y", "-f", "lavfi", "-i", &filter]).arg(&tone).status().unwrap().success());
        Command::new("powershell").args(["-NoProfile", "-Command", &format!("(New-Object System.Media.SoundPlayer '{}').PlaySync()", tone.display())]).spawn().unwrap()
    };
    let (mut game, mut other) = (hum(25.0), hum(35.0));
    std::thread::sleep(Duration::from_secs(2));
    let kinds = [("everything", Sound::Everything), ("only-game", Sound::Game(game.id())), ("separate", Sound::Separate(game.id()))];
    let engines = kinds.map(|(name, kind)| (name, Engine::start(config(0, kind), Target::default()).unwrap()));
    std::thread::sleep(Duration::from_secs(7));
    let clips = engines.map(|(name, engine)| save(&engine, 5, &temp(&format!("{name}.mp4"))).path);
    let _ = (game.kill(), other.kill());

    // How strong each of the two tones is in every track of every clip.
    let level = |pcm: &[f32], hertz: f64| {
        let turn = |i: usize| i as f64 * hertz * std::f64::consts::TAU / RATE as f64;
        let (re, im) = pcm.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| (re + *v as f64 * turn(i).cos(), im + *v as f64 * turn(i).sin()));
        2.0 * f64::hypot(re, im) / pcm.len() as f64
    };
    let heard = clips.map(|file| {
        let names = mp4::probe(&file).unwrap().audio;
        let levels: Vec<_> = (0..names.len()).map(|t| sound(&file, t)).map(|pcm| (level(&pcm, 25.0), level(&pcm, 35.0))).collect();
        println!("{:?}", names.iter().zip(&levels).map(|(n, (g, o))| format!("{n}: game {g:.1}, other {o:.1}")).collect::<Vec<_>>());
        (names, levels)
    });
    let (on, off) = (|v: f64| v > 40.0, |v: f64| v < 4.0);
    let [everything, only, separate] = heard;
    assert_eq!(everything.0, ["Computer sound"]);
    assert!(on(everything.1[0].0) && on(everything.1[0].1), "the test tones did not play");
    assert_eq!(only.0, ["Game"]);
    assert!(on(only.1[0].0), "the game is missing");
    assert!(off(only.1[0].1), "another program can be heard");
    assert_eq!(separate.0, ["Everything", "Game", "Other apps"]);
    assert!(on(separate.1[0].0) && on(separate.1[0].1), "the mix is incomplete");
    assert!(on(separate.1[1].0) && off(separate.1[1].1) && off(separate.1[2].0) && on(separate.1[2].1), "the tracks are not separate");
}

/// Two presses in quick succession give two complete clips, and buffering carries on.
#[test]
#[ignore = "needs a screen and a sound device"]
fn two_quick_saves_and_a_recording() {
    let _com = ComGuard::new().unwrap();
    // The usual run is short. `CLIPER_TEST_SECS=40` tries it with long clips in the best quality.
    let secs: u32 = std::env::var("CLIPER_TEST_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let mut cfg = config(if secs > 5 { 2 } else { 0 }, Sound::Everything);
    cfg.constant_load = true;
    // A tiny budget forces most of the buffer onto the disk.
    cfg.ram_budget = 64 << 10;
    let engine = Engine::start(cfg, Target::default()).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    engine.start_recording(temp("rec.mp4")).unwrap();
    std::thread::sleep(Duration::from_secs(secs as u64 - 1));
    let (tx, rx) = mpsc::channel();
    for n in 0..2 {
        let tx = tx.clone();
        engine.save(secs, temp(&format!("quick{n}.mp4")), move |r| tx.send(r).unwrap());
    }
    let clips: Vec<_> = (0..2).map(|_| rx.recv().unwrap().unwrap()).collect();
    let stats = engine.stats();
    // Pausing removes the paused time instead of leaving a hole.
    engine.set_paused(true);
    std::thread::sleep(Duration::from_secs(2));
    engine.set_paused(false);
    std::thread::sleep(Duration::from_secs(2));
    let recording = engine.stop_recording().unwrap();
    let after = save(&engine, 4, &temp("after.mp4"));
    // Quitting right after the key was pressed must not cost the clip.
    engine.save(4, temp("last.mp4"), move |r| tx.send(r).unwrap());
    drop(engine);
    let last = rx.recv().unwrap().unwrap();
    println!("{clips:?}\n{recording:?}\n{after:?}\n{last:?}\n{stats:?}");
    assert!(stats.total_bytes > stats.ram_bytes, "nothing was moved to disk");
    assert_eq!(recording.len(), 1, "a pause must not split the recording");
    for w in clips.iter().chain(&recording).chain([&after, &last]) {
        decode(&w.path, &["-map", "0", "-f", "null"]);
        let info = mp4::probe(&w.path).unwrap();
        assert!((info.seconds - w.seconds).abs() < 0.05);
    }
    let secs = secs as f64;
    assert!(clips.iter().all(|c| (secs..secs + 1.2).contains(&c.seconds)));
    assert!([&after, &last].iter().all(|c| (3.8..5.3).contains(&c.seconds)));
    assert!((secs + 0.5..secs + 2.2).contains(&recording[0].seconds), "the pause must be missing: {}", recording[0].seconds);
}

/// A recording begins when it is asked for, not with the next regular keyframe up to a second later.
#[test]
#[ignore = "needs a screen and a sound device"]
fn a_recording_begins_at_once() {
    let _com = ComGuard::new().unwrap();
    let mut cfg = config(1, Sound::Everything);
    cfg.constant_load = true;
    let engine = Engine::start(cfg, Target::default()).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    // Every attempt falls into another moment between two pictures.
    for n in 0..16 {
        let file = temp("begin.mp4");
        let began = std::time::Instant::now();
        engine.start_recording(file.clone()).unwrap();
        std::thread::sleep(Duration::from_millis(300 + 7 * n));
        let made = engine.stop_recording().unwrap();
        let wanted = began.elapsed().as_secs_f64();
        std::fs::remove_file(&file).unwrap();
        println!("asked for {wanted:.3} s, got {:.3} s", made[0].seconds);
        assert!((made[0].seconds - wanted).abs() < 0.15, "attempt {n} is {:.3} s long instead of {wanted:.3} s", made[0].seconds);
    }
}

/// A window that flashes and ticks once per second, and remembers exactly when.
mod beacon {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
    use windows::core::w;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Dwm::DwmFlush;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub const W: i32 = 300;
    pub const H: i32 = 120;
    pub const TICK: usize = 1440;
    pub const COLOURS: [[u8; 3]; 6] = [[220, 40, 40], [40, 200, 60], [50, 80, 220], [40, 40, 40], [128, 128, 128], [235, 235, 235]];

    /// When a flash was visible and when Windows mixed its tick, on the engine's clock.
    pub struct Event {
        pub seen: i64,
        pub mixed: i64,
    }

    static ON: AtomicBool = AtomicBool::new(false);
    static STOP: AtomicBool = AtomicBool::new(false);
    static DUE: AtomicU32 = AtomicU32::new(0);

    pub struct Beacon {
        window: std::thread::JoinHandle<Vec<i64>>,
        sound: std::thread::JoinHandle<Vec<i64>>,
    }

    impl Beacon {
        pub fn stop(self) -> Vec<Event> {
            STOP.store(true, SeqCst);
            let (seen, mixed) = (self.window.join().unwrap(), self.sound.join().unwrap());
            seen.into_iter().zip(mixed).map(|(seen, mixed)| Event { seen, mixed }).collect()
        }
    }

    pub fn start(x: i32, y: i32) -> Beacon {
        STOP.store(false, SeqCst);
        Beacon { window: std::thread::spawn(move || unsafe { window(x, y) }), sound: std::thread::spawn(|| unsafe { sound() }) }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg != WM_PAINT {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let fill = |l, t, r, b, c: [u8; 3]| {
            let brush = CreateSolidBrush(COLORREF(u32::from_le_bytes([c[0], c[1], c[2], 0])));
            FillRect(dc, &RECT { left: l, top: t, right: r, bottom: b }, brush);
            let _ = DeleteObject(brush.into());
        };
        let v = if ON.load(SeqCst) { 255 } else { 0 };
        fill(0, 0, W / 2, H, [v; 3]);
        for (i, c) in COLOURS.iter().enumerate() {
            let (x, y) = (W / 2 + (i as i32 % 3) * W / 6, (i as i32 / 3) * H / 2);
            fill(x, y, x + W / 6, y + H / 2, *c);
        }
        let _ = EndPaint(hwnd, &ps);
        LRESULT(0)
    }

    unsafe fn window(x: i32, y: i32) -> Vec<i64> {
        let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("CliperBeacon"), ..Default::default() };
        RegisterClassW(&class);
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(style, w!("CliperBeacon"), w!(""), WS_POPUP, x, y, W, H, None, None, None, None).unwrap();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let mut seen = Vec::new();
        while !STOP.load(SeqCst) {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            if DUE.load(SeqCst) as usize > seen.len() {
                for on in [true, false] {
                    ON.store(on, SeqCst);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    let _ = UpdateWindow(hwnd);
                    let _ = DwmFlush();
                    if on {
                        seen.push(clock::now());
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = DestroyWindow(hwnd);
        seen
    }

    unsafe fn sound() -> Vec<i64> {
        let _com = ComGuard::new().unwrap();
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let client: IAudioClient = devices.GetDefaultAudioEndpoint(eRender, eConsole).unwrap().Activate(CLSCTX_ALL, None).unwrap();
        let format = WAVEFORMATEX { wFormatTag: 1, nChannels: 2, nSamplesPerSec: RATE as u32, nAvgBytesPerSec: RATE as u32 * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 600_000, 0, &format, None).unwrap();
        let render: IAudioRenderClient = client.GetService().unwrap();
        let size = client.GetBufferSize().unwrap();
        let mark = burst(TICK);
        let (mut written, mut mixed) = (0usize, Vec::new());
        let mut next = RATE; // the first tick, one second in
        client.Start().unwrap();
        while !STOP.load(SeqCst) {
            let room = (size - client.GetCurrentPadding().unwrap()) as usize;
            if room > 0 {
                let p = render.GetBuffer(room as u32).unwrap().cast::<i16>();
                for i in 0..room {
                    let n = written + i;
                    let v = if n >= next && n < next + TICK { mark[n - next] * 600.0 } else { 0.0 };
                    *p.add(i * 2) = v as i16;
                    *p.add(i * 2 + 1) = v as i16;
                }
                render.ReleaseBuffer(room as u32, 0).unwrap();
                if (written..written + room).contains(&next) {
                    DUE.fetch_add(1, SeqCst); // the window flashes while this waits to be played
                }
                written += room;
            }
            // Windows takes sound out of the buffer at the moment it mixes it.
            let taken = written - client.GetCurrentPadding().unwrap() as usize;
            if taken > next && mixed.len() < next / RATE {
                mixed.push(clock::now());
            }
            if written > next + TICK && mixed.len() == next / RATE {
                next += RATE;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = client.Stop();
        DUE.store(0, SeqCst);
        mixed
    }
}
