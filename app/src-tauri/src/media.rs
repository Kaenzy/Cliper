//! Runs the bundled FFmpeg as a separate, low-priority process. Never used while capturing.

use crate::library::{Clip, Library};
use serde::Serialize;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, IDLE_PRIORITY_CLASS};

pub const CANCELLED: &str = "Cancelled";

/// FFmpeg next to Cliper, or in the project folder during development.
pub fn ffmpeg() -> &'static Path {
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    EXE.get_or_init(|| {
        let near = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("ffmpeg.exe")));
        near.filter(|p| p.exists()).unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/ffmpeg-lgpl/ffmpeg-n8.1-latest-win64-lgpl-8.1/bin/ffmpeg.exe")
        })
    })
}

/// Windows ends every process in this group together with Cliper, even after a crash.
fn group() -> HANDLE {
    static JOB: OnceLock<isize> = OnceLock::new();
    HANDLE(*JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, None) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const info).cast(), size_of_val(&info) as u32);
        job.0 as isize
    }) as _)
}

/// Runs FFmpeg to the end. `progress` receives the position in the output in seconds.
pub fn run(args: &[String], idle: bool, cancel: &AtomicBool, mut progress: impl FnMut(f64)) -> Result<(), String> {
    let priority = if idle { IDLE_PRIORITY_CLASS } else { BELOW_NORMAL_PRIORITY_CLASS };
    let mut child = Command::new(ffmpeg())
        .args(["-hide_banner", "-nostdin", "-v", "error", "-nostats", "-progress", "pipe:1", "-stats_period", "0.2", "-y"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0 | priority.0)
        .spawn()
        .map_err(|e| format!("FFmpeg could not start: {e}"))?;
    let _ = unsafe { AssignProcessToJobObject(group(), HANDLE(child.as_raw_handle())) };
    let (tx, rx) = mpsc::channel();
    let out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<i64>().ok()) {
                let _ = tx.send(us as f64 / 1e6);
            }
        }
    });
    let errors = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let stopped = loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(t) => progress(t),
            Err(mpsc::RecvTimeoutError::Disconnected) => break false,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancel.load(Relaxed) {
            let _ = child.kill();
            break true;
        }
    };
    let status = child.wait().map_err(|e| e.to_string())?;
    let _ = reader.join();
    let text = errors.join().unwrap_or_default();
    if stopped {
        return Err(CANCELLED.into());
    }
    if status.success() {
        return Ok(());
    }
    // The first line usually names the cause; later ones are consequences.
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("FFmpeg failed");
    Err(line.rsplit_once("] ").map_or(line, |(_, l)| l).to_string())
}

pub fn args<const N: usize>(list: [&str; N]) -> Vec<String> {
    list.map(String::from).to_vec()
}

/// Number of small pictures in a strip.
pub const FRAMES: usize = 12;

/// One at a time, so that opening a big library does not flood a slow computer.
static TURN: Mutex<()> = Mutex::new(());

/// Whether a picture is really there. On a full disk, FFmpeg leaves empty files behind.
fn made(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.len() > 0)
}

/// Makes the preview picture and the strip for hovering, if missing.
pub fn pictures(library: &Library, clip: &Clip) -> Result<(), String> {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let [thumb, strip] = ["thumb.jpg", "strip.jpg"].map(|k| library.picture(clip.id, k));
    if made(&thumb) && made(&strip) {
        return Ok(());
    }
    let input = clip.path.to_string_lossy().to_string();
    // Every picture is read from its own position, so long recordings take no longer than short ones.
    let mut a = Vec::new();
    let step = clip.seconds / FRAMES as f64;
    // The best moment is usually shortly before the key was pressed.
    let best = (clip.seconds - 5.0).max(clip.seconds * 0.6);
    for t in (0..FRAMES).map(|i| (i as f64 + 0.5) * step).chain([best]) {
        a.extend(args(["-threads", "1", "-an", "-skip_frame", "nokey", "-ss", &format!("{t:.3}"), "-noaccurate_seek", "-i", &input]));
    }
    // A picture from before the position counts as too early and would be dropped, hence `setpts`.
    let fill = |w: u32, h: u32| format!("trim=end_frame=1,setpts=0,scale={w}:{h}:force_original_aspect_ratio=increase:flags=area:out_range=full,crop={w}:{h},setsar=1,format=yuvj420p");
    let mut graph: String = (0..FRAMES).map(|i| format!("[{i}:v]{}[f{i}];", fill(320, 180))).collect();
    graph += &(0..FRAMES).map(|i| format!("[f{i}]")).collect::<String>();
    graph += &format!("hstack={FRAMES}[strip];[{FRAMES}:v]{}[thumb]", fill(640, 360));
    a.extend(args(["-filter_complex", &graph]));
    for (label, file, quality) in [("[strip]", &strip, "5"), ("[thumb]", &thumb, "3")] {
        a.extend(args(["-map", label, "-frames:v", "1", "-q:v", quality, "-c:v", "mjpeg", "-f", "image2", "-update", "1", &file.to_string_lossy()]));
    }
    run(&a, true, &AtomicBool::new(false), |_| {})?;
    // Without this answer the dashboard would ask again and again.
    if made(&thumb) && made(&strip) { Ok(()) } else { Err("There is no picture in this file.".into()) }
}

/// Makes the pictures that had to wait for the end of a game, newest clip first. What is missing
/// is looked up in the library, so that a restart in between forgets nothing.
pub struct Later {
    free: Arc<AtomicBool>,
    wake: mpsc::SyncSender<()>,
}

impl Later {
    pub fn start(library: Arc<Library>) -> Later {
        let free = Arc::new(AtomicBool::new(false));
        let (wake, rx) = mpsc::sync_channel(1);
        let go = free.clone();
        std::thread::spawn(move || {
            let mut tried = HashSet::new();
            while rx.recv().is_ok() {
                catch_up(&library, &go, &mut tried, |c| {
                    let _ = pictures(&library, c);
                    // Lets the dashboard go first, if it waits for a picture somebody can see.
                    std::thread::sleep(Duration::from_millis(100));
                });
            }
        });
        Later { free, wake }
    }

    /// Whether the computer is free, which means that no game is open.
    pub fn allow(&self, free: bool) {
        self.free.store(free, Relaxed);
        self.look();
    }

    /// Looks for clips without a picture, now or when the game is over.
    pub fn look(&self) {
        let _ = self.wake.try_send(());
    }
}

/// Goes through the clips until a game starts. A file without a picture is tried only once.
fn catch_up(library: &Library, free: &AtomicBool, tried: &mut HashSet<i64>, mut make: impl FnMut(&Clip)) {
    if !free.load(Relaxed) {
        return;
    }
    let missing = |c: &Clip| ["thumb.jpg", "strip.jpg"].iter().any(|k| !made(&library.picture(c.id, k)));
    for c in library.clips().unwrap_or_default().iter().filter(|c| missing(c)) {
        if !free.load(Relaxed) {
            return;
        }
        if tried.insert(c.id) {
            make(c);
        }
    }
}

/// Small pictures of the whole clip in one image, for the editor's timeline.
#[derive(Clone, Debug, Serialize)]
pub struct Film {
    pub path: PathBuf,
    pub columns: usize,
    pub count: usize,
    /// Seconds between two pictures.
    pub every: f64,
    pub width: u32,
    pub height: u32,
}

pub fn film(library: &Library, clip: &Clip, keyframes: usize) -> Result<Film, String> {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let path = library.picture(clip.id, "film.jpg");
    let skip = keyframes.div_ceil(100).max(1);
    let count = keyframes.div_ceil(skip).max(1);
    let height = 90;
    let width = ((clip.width as f64 / clip.height.max(1) as f64 * height as f64 / 2.0).round() as u32 * 2).clamp(40, 320);
    let film = Film { path, columns: 10, count, every: clip.seconds / count as f64, width, height };
    if !made(&film.path) {
        let filter = format!("select='not(mod(n,{skip}))',scale={width}:{height}:flags=area:out_range=full,setsar=1,format=yuvj420p,tile=10x{}", count.div_ceil(10));
        // Only keyframes are read from the disk, one per second.
        let a = args(["-discard:v", "nokey", "-skip_frame", "nokey", "-an", "-i", &clip.path.to_string_lossy(), "-vf", &filter]);
        let out = args(["-frames:v", "1", "-fps_mode", "passthrough", "-q:v", "5", "-c:v", "mjpeg", "-f", "image2", "-update", "1", &film.path.to_string_lossy()]);
        run(&[a, out].concat(), false, &AtomicBool::new(false), |_| {})?;
    }
    Ok(film)
}

/// A graph of the sound for every track, white on transparent.
pub fn waves(library: &Library, clip: &Clip) -> Result<Vec<PathBuf>, String> {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let files: Vec<PathBuf> = (0..clip.tracks.len()).map(|i| library.picture(clip.id, &format!("wave-{i}.png"))).collect();
    if files.iter().all(|f| made(f)) {
        return Ok(files);
    }
    let graph: Vec<String> = (0..files.len()).map(|i| format!("[0:a:{i}]aformat=channel_layouts=mono,showwavespic=s=2400x96:colors=white:scale=sqrt:filter=peak[w{i}]")).collect();
    let mut a = args(["-vn", "-i", &clip.path.to_string_lossy(), "-filter_complex", &graph.join(";")]);
    for (i, f) in files.iter().enumerate() {
        a.extend(args(["-map", &format!("[w{i}]"), "-frames:v", "1", "-c:v", "png", "-f", "image2", "-update", "1", &f.to_string_lossy()]));
    }
    run(&a, false, &AtomicBool::new(false), |_| {})?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::sandbox;

    #[test]
    fn empty_files_are_not_taken_for_pictures() {
        let (lib, clips) = sandbox("pictures");
        let path = clips.join("clip.mp4");
        std::fs::write(&path, include_bytes!("../tests/sample.mp4")).unwrap();
        let clip = lib.add(&path, 0).unwrap();
        let files = ["thumb.jpg", "strip.jpg"].map(|k| lib.picture(clip.id, k));
        for f in &files {
            std::fs::write(f, b"").unwrap();
        }
        // Otherwise the dashboard would try to show them again and again.
        assert!(pictures(&lib, &clip).is_err() || files.iter().all(|f| made(f)));
        for f in &files {
            std::fs::write(f, b"a picture").unwrap();
        }
        assert_eq!(pictures(&lib, &clip), Ok(()));
        assert_eq!(std::fs::read(&files[0]).unwrap(), b"a picture", "what is there stays");
    }

    #[test]
    fn put_off_pictures_are_made_after_the_game() {
        let (lib, clips) = sandbox("later");
        let ids = [1, 2, 3].map(|n| {
            let path = clips.join(format!("Rust – 2026-01-31 21-04-3{n}.mp4"));
            std::fs::write(&path, include_bytes!("../tests/sample.mp4")).unwrap();
            lib.add(&path, 0).unwrap().id
        });
        let (free, mut tried, asked) = (AtomicBool::new(false), HashSet::new(), Mutex::new(Vec::new()));
        let make = |c: &Clip| {
            asked.lock().unwrap().push(c.id);
            // The oldest file is damaged. The others get their pictures.
            for k in ["thumb.jpg", "strip.jpg"].iter().filter(|_| c.id != ids[0]) {
                std::fs::write(lib.picture(c.id, k), b"a picture").unwrap();
            }
        };
        catch_up(&lib, &free, &mut tried, make);
        assert!(asked.lock().unwrap().is_empty(), "a game is running");
        free.store(true, Relaxed);
        catch_up(&lib, &free, &mut tried, |c| {
            make(c);
            free.store(false, Relaxed);
        });
        assert_eq!(*asked.lock().unwrap(), [ids[2]], "the next game started during the first picture");
        free.store(true, Relaxed);
        catch_up(&lib, &free, &mut tried, make);
        catch_up(&lib, &free, &mut tried, make);
        assert_eq!(*asked.lock().unwrap(), [ids[2], ids[1], ids[0]], "newest first, and each only once");
        catch_up(&lib, &free, &mut HashSet::new(), make);
        assert_eq!(asked.lock().unwrap()[3..], [ids[0]], "after a restart, only what is still missing");
    }
}
