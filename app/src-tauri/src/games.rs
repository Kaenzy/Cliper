//! Works out which game is running from window positions and file locations. It never looks inside
//! a game's process, so anti-cheat has nothing to object to.

use crate::settings::{Program, Settings};
use crate::shell;
use cliper_engine::capture::crop;
use cliper_engine::engine::Target;
use cliper_engine::gpu::wide;
use cliper_engine::sysinfo::GpuMeter;
use std::path::{Path, PathBuf};
use windows::core::{w, BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Games whose program or folder name is not what people call them.
const KNOWN: &[(&str, &str)] = &[
    ("cs2.exe", "Counter-Strike 2"),
    ("csgo.exe", "CS:GO"),
    ("valorant-win64-shipping.exe", "VALORANT"),
    ("league of legends.exe", "League of Legends"),
    ("fortniteclient-win64-shipping.exe", "Fortnite"),
    ("robloxplayerbeta.exe", "Roblox"),
    ("minecraft.windows.exe", "Minecraft"),
    ("r5apex.exe", "Apex Legends"),
    ("r5apex_dx12.exe", "Apex Legends"),
    ("gta5.exe", "GTA V"),
    ("gta5_enhanced.exe", "GTA V"),
    ("rustclient.exe", "Rust"),
    ("tslgame.exe", "PUBG"),
    ("dota2.exe", "Dota 2"),
    ("rocketleague.exe", "Rocket League"),
    ("overwatch.exe", "Overwatch 2"),
    ("wow.exe", "World of Warcraft"),
    ("rainbowsix.exe", "Rainbow Six Siege"),
    ("rainbowsix_be.exe", "Rainbow Six Siege"),
    ("osu!.exe", "osu!"),
    ("genshinimpact.exe", "Genshin Impact"),
    ("escapefromtarkov.exe", "Escape from Tarkov"),
    ("worldoftanks.exe", "World of Tanks"),
    ("cod.exe", "Call of Duty"),
    ("fivem_gtaprocess.exe", "FiveM"),
];

/// Folders that stores install games into. The next folder is the game's name.
const STORES: &[&str] = &[
    "\\steamapps\\common\\",
    "\\epic games\\",
    "\\riot games\\",
    "\\xboxgames\\",
    "\\gog galaxy\\games\\",
    "\\gog games\\",
    "\\ubisoft game launcher\\games\\",
    "\\ea games\\",
    "\\origin games\\",
    "\\rockstar games\\",
    "\\hoyoplay\\games\\",
];

/// Parts of names that belong to launchers and helpers next to games.
const HELPERS: &[&str] = &[
    "launcher", "crash", "setup", "install", "unins", "redist", "anticheat", "webhelper", "bootstrap", "updater", "config", "riotclient", "social club",
    "wallpaper32", "wallpaper64", "vrmonitor", "vrserver", "soundpad", "blender", "obs64", "aseprite", "godot", "rpgmaker", "vtube studio",
];

/// Programs that are often fullscreen without being a game.
const NOT_GAMES: &[&str] = &[
    "chrome", "firefox", "msedge", "opera", "brave", "vivaldi", "browser", "iexplore", "explorer", "applicationframehost", "searchhost", "lockapp", "startmenuexperiencehost",
    "shellexperiencehost", "discord", "slack", "teams", "ms-teams", "zoom", "skype", "telegram", "whatsapp", "vlc", "mpc-hc64", "mpc-be64", "mpv", "potplayermini64", "wmplayer",
    "microsoft.media.player", "video.ui", "netflix", "spotify", "photos", "powerpnt", "winword", "excel", "acrord32", "acrobat", "code", "devenv", "obs64", "mstsc", "teamviewer", "anydesk",
    "parsecd", "photoshop", "premiere", "afterfx", "resolve", "blender", "unity", "unrealeditor", "steam", "epicgameslauncher", "nvidia overlay", "nvcontainer", "cliper", "medal",
    "taskmgr", "windowsterminal", "powershell", "cmd", "conhost", "notepad", "screenclippinghost", "snippingtool",
];

/// Games never have a smaller picture than this many pixels. Their first windows often do.
const SMALLEST: i32 = 320 * 240;

#[derive(Clone, Debug, PartialEq)]
enum Verdict {
    Game(String),
    /// Fullscreen and unknown: a game if it also keeps the graphics chip busy.
    Maybe(String),
    No,
}

/// What can be seen of a window from outside.
#[derive(Default)]
struct Look {
    title: String,
    class: String,
    fullscreen: bool,
}

fn classify(exe: &Path, look: &Look, s: &Settings) -> Verdict {
    let file = exe.file_name().unwrap_or_default().to_string_lossy().to_string();
    let lower = file.to_lowercase();
    let listed = |list: &[Program]| list.iter().find(|p| p.exe.eq_ignore_ascii_case(&file)).map(|p| p.name.clone());
    if listed(&s.ignored).is_some() {
        return Verdict::No;
    }
    if let Some(name) = listed(&s.games) {
        return Verdict::Game(name);
    }
    if let Some((_, name)) = KNOWN.iter().find(|(e, _)| *e == lower) {
        return Verdict::Game(name.to_string());
    }
    let path = exe.to_string_lossy();
    let path_lower = path.to_lowercase();
    if HELPERS.iter().any(|h| lower.contains(h)) {
        return Verdict::No;
    }
    for store in STORES {
        // Only plain letters change case here, so positions match in both strings.
        let Some(at) = path_lower.find(store).filter(|_| path_lower.len() == path.len()) else { continue };
        let rest = &path[at + store.len()..];
        if let Some((folder, _)) = rest.split_once('\\') {
            if !HELPERS.iter().any(|h| folder.to_lowercase().contains(h)) {
                return Verdict::Game(tidy(folder));
            }
        }
    }
    if lower == "javaw.exe" || lower == "java.exe" {
        return if is_minecraft(look) { Verdict::Game("Minecraft".into()) } else { Verdict::No };
    }
    let stem = lower.trim_end_matches(".exe");
    if look.fullscreen && !NOT_GAMES.iter().any(|n| stem == *n || (n.len() > 6 && stem.starts_with(n))) {
        return Verdict::Maybe(tidy(file.trim_end_matches(".exe")));
    }
    Verdict::No
}

/// Whether a Java window is Minecraft. All its versions, clients and mod packs open their window
/// with one of two libraries, whatever the title says. The oldest versions only have the title.
fn is_minecraft(look: &Look) -> bool {
    let clients = ["Minecraft", "Lunar Client", "Badlion", "Feather", "LabyMod"];
    matches!(look.class.as_str(), "GLFW30" | "LWJGL") || (look.title != "Minecraft server" && clients.iter().any(|c| look.title.contains(c)))
}

/// Makes a name safe to use in a file name.
pub fn tidy(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control() && !"<>\"/\\|?*™®©".contains(*c)).map(|c| if c == ':' { '-' } else { c }).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = clean.chars().take(60).collect();
    let short = short.trim_matches(|c| c == '.' || c == ' ' || c == '-');
    if short.is_empty() { "Clip".into() } else { short.into() }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Game {
    pub name: String,
    pub pid: u32,
}

/// What is going on, as far as recording is concerned.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub game: Game,
    /// The game is on screen and nothing else covers it.
    pub visible: bool,
    /// The game is in front and fills its screen, so there is nothing else to see on it.
    pub alone: bool,
    pub target: Target,
}

struct Process(HANDLE);

impl Process {
    fn open(pid: u32) -> Option<Process> {
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok().map(Process) }
    }

    fn path(&self) -> Option<PathBuf> {
        let (mut buf, mut n) = ([0u16; 1024], 1024);
        unsafe { QueryFullProcessImageNameW(self.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).ok()? };
        Some(String::from_utf16_lossy(&buf[..n as usize]).into())
    }

    fn is_running(&self) -> bool {
        let mut code = 0;
        unsafe { GetExitCodeProcess(self.0, &mut code).is_ok() && code == 259 }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Running {
    game: Game,
    process: Process,
    window: HWND,
    size: i32,
    /// The game's window that was in front last, and for how many rounds.
    front: (HWND, u32),
}

/// Remembers what it already looked at, so a check once per second costs next to nothing.
#[derive(Default)]
pub struct Detector {
    current: Option<Running>,
    seen: Option<(isize, u32, bool, Verdict)>,
    meter: Option<(u32, GpuMeter)>,
    area: Option<Option<RECT>>,
    settled: Option<Option<RECT>>,
}

// Window handles are only numbers to us; they are used from the one thread that owns this.
unsafe impl Send for Detector {}

impl Detector {
    /// Forgets earlier verdicts, for example after the user edited the game list.
    pub fn reset(&mut self) {
        *self = Detector::default();
    }

    pub fn update(&mut self, s: &Settings) -> Option<Scene> {
        let front = unsafe { GetForegroundWindow() };
        let pid = process_of(front);
        if self.current.as_ref().is_some_and(|c| !c.process.is_running()) {
            self.current = None;
        }
        match &mut self.current {
            Some(c) if c.game.pid == pid => {
                let size = pixels(front);
                let gone = !unsafe { IsWindowVisible(c.window) }.as_bool();
                c.front = if c.front.0 == front { (front, c.front.1 + 1) } else { (front, 1) };
                // Emulators show the game in a second window next to their list. A message belongs
                // to another window, those do not.
                let stays = c.front.1 > 3 && unsafe { GetWindow(front, GW_OWNER) }.is_err();
                // The size of a minimised window is unknown, so the last one is kept.
                if size > 0 && (front == c.window || takes_over(size, c.size, gone || stays)) {
                    (c.window, c.size) = (front, size);
                }
            }
            _ => {
                let size = pixels(front);
                if let Some(game) = self.check(front, pid, s).filter(|_| size >= SMALLEST) {
                    if let Some(process) = Process::open(pid) {
                        self.current = Some(Running { game, process, window: front, size, front: (front, 1) });
                        (self.area, self.settled) = (None, None);
                    }
                }
            }
        }
        let c = self.current.as_ref()?;
        let (window, game) = (c.window, c.game.clone());
        let (monitor, id) = monitor_of(window);
        let place = client_rect(window).unwrap_or(monitor);
        let visible = unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() } && (pid == game.pid || !covers(front, place));
        if visible {
            // Follow a window only once it stopped moving.
            let area = crop(place, monitor);
            if self.settled.is_none() || self.area == Some(area) {
                self.settled = Some(area);
            }
            self.area = Some(area);
        }
        let alone = visible && front == window && overlap(place, monitor) >= 1.0;
        let target = Target { monitor: Some(id), area: self.settled.flatten(), window: Some(window.0 as isize), exclusive: has_a_screen_to_itself() };
        Some(Scene { game, visible, alone, target })
    }

    fn check(&mut self, window: HWND, pid: u32, s: &Settings) -> Option<Game> {
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let fullscreen = is_fullscreen(window);
        let key = (window.0 as isize, pid, fullscreen);
        let known = self.seen.as_ref().filter(|(w, p, f, _)| (*w, *p, *f) == key).map(|s| s.3.clone());
        let verdict = known.unwrap_or_else(|| {
            let look = Look { title: title(window), class: class(window), fullscreen };
            let v = Process::open(pid).and_then(|p| p.path()).map_or(Verdict::No, |exe| match classify(&exe, &look, s) {
                Verdict::Maybe(name) => Verdict::Maybe(shell::product_name(&exe).map_or(name, |n| tidy(&n))),
                v => v,
            });
            // Java windows get their title late, so keep asking about those that are not games yet.
            if v != Verdict::No || fullscreen {
                self.seen = Some((key.0, key.1, key.2, v.clone()));
            }
            v
        });
        match verdict {
            Verdict::Game(name) => Some(Game { name, pid }),
            Verdict::Maybe(name) => {
                if self.meter.as_ref().is_none_or(|(p, _)| *p != pid) {
                    self.meter = GpuMeter::new(pid).map(|m| (pid, m));
                    return None; // the first reading covers no time yet
                }
                let busy = self.meter.as_mut().is_some_and(|(_, m)| m.read().0 >= 10.0);
                busy.then(|| {
                    self.meter = None;
                    Game { name, pid }
                })
            }
            Verdict::No => None,
        }
    }
}

/// The program a window belongs to.
fn process_of(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(content(window), Some(&mut pid)) };
    pid
}

/// Store apps, such as older versions of Minecraft Bedrock, sit in a frame that belongs to Windows.
/// Only the window inside it tells which program it is.
fn content(window: HWND) -> HWND {
    if class(window) != "ApplicationFrameWindow" {
        return window;
    }
    unsafe { FindWindowExW(Some(window), None, w!("Windows.UI.Core.CoreWindow"), None) }.unwrap_or(window)
}

fn title(window: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetWindowTextW(window, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn class(window: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(window, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn monitor_of(window: HWND) -> (RECT, String) {
    describe(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) })
}

fn describe(monitor: HMONITOR) -> (RECT, String) {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let _ = unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) };
    (info.monitorInfo.rcMonitor, wide(&info.szDevice))
}

/// The picture area of a window in screen coordinates, without title bar and borders.
fn client_rect(window: HWND) -> Option<RECT> {
    let (mut r, mut at) = (RECT::default(), POINT::default());
    unsafe {
        GetClientRect(window, &mut r).ok()?;
        ClientToScreen(window, &mut at).ok().ok()?;
    }
    (r.right > 0 && r.bottom > 0).then_some(RECT { left: at.x, top: at.y, right: at.x + r.right, bottom: at.y + r.bottom })
}

fn pixels(window: HWND) -> i32 {
    client_rect(window).map_or(0, |r| (r.right - r.left) * (r.bottom - r.top))
}

fn is_fullscreen(window: HWND) -> bool {
    let (m, _) = monitor_of(window);
    let mut r = RECT::default();
    let style = unsafe {
        let _ = GetWindowRect(window, &mut r);
        GetWindowLongPtrW(window, GWL_STYLE) as u32
    };
    let covers = r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom;
    // A maximised window with a hidden taskbar also covers the screen, but has a title bar.
    covers && style & WS_CAPTION.0 != WS_CAPTION.0 && !matches!(class(window).as_str(), "Progman" | "WorkerW")
}

/// Whether a game goes on in another of its windows, as after a start screen. A small one next to
/// the real one, such as a message, does not count, unless `surely`. Sizes are in pixels.
fn takes_over(new: i32, old: i32, surely: bool) -> bool {
    new >= SMALLEST && (surely || new >= old / 2)
}

/// Whether Windows says that a game took over a screen completely.
fn has_a_screen_to_itself() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// Whether `window` hides a good part of `place`. Recording it could show something private.
fn covers(window: HWND, place: RECT) -> bool {
    if window.is_invalid() || matches!(class(window).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
        return false;
    }
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(window, &mut r) };
    overlap(r, place) >= 0.25
}

/// The part of `b` that lies under `a`, from 0 to 1.
fn overlap(a: RECT, b: RECT) -> f64 {
    let w = (a.right.min(b.right) - a.left.max(b.left)).max(0) as f64;
    let h = (a.bottom.min(b.bottom) - a.top.max(b.top)).max(0) as f64;
    w * h / ((b.right - b.left) as f64 * (b.bottom - b.top) as f64).max(1.0)
}

/// The screen that shows the window in front.
pub fn front_monitor() -> String {
    monitor_of(unsafe { GetForegroundWindow() }).1
}

pub fn main_monitor() -> String {
    let m = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    describe(m).1
}

/// Whether one of Cliper's own windows is in front.
pub fn cliper_is_in_front() -> bool {
    process_of(unsafe { GetForegroundWindow() }) == std::process::id()
}

/// Programs with a visible window, for the "Add a game" list.
pub fn open_programs() -> Vec<Program> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<Program>);
        let normal = IsWindowVisible(window).as_bool() && GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0 && GetWindowTextLengthW(window) > 0;
        let pid = process_of(window);
        if normal && pid != std::process::id() {
            if let Some(path) = Process::open(pid).and_then(|p| p.path()) {
                let exe = path.file_name().unwrap_or_default().to_string_lossy().to_string();
                let system = ["explorer.exe", "applicationframehost.exe", "textinputhost.exe", "systemsettings.exe", "shellexperiencehost.exe"];
                if !system.contains(&exe.to_lowercase().as_str()) && !list.iter().any(|p: &Program| p.exe == exe) {
                    let name = shell::product_name(&path).unwrap_or_else(|| exe.trim_end_matches(".exe").into());
                    list.push(Program { name: tidy(&name), exe });
                }
            }
        }
        true.into()
    }
    let mut list: Vec<Program> = Vec::new();
    let _ = unsafe { EnumWindows(Some(each), LPARAM((&raw mut list) as isize)) };
    list.sort_by_key(|p| p.name.to_lowercase());
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judge(path: &str, title: &str, fullscreen: bool) -> Verdict {
        classify(Path::new(path), &Look { title: title.into(), fullscreen, ..Default::default() }, &Settings::default())
    }

    fn game(name: &str) -> Verdict {
        Verdict::Game(name.into())
    }

    #[test]
    fn recognises_games_by_where_they_are_installed() {
        assert_eq!(judge(r"D:\SteamLibrary\steamapps\common\Hollow Knight\hollow_knight.exe", "", false), game("Hollow Knight"));
        assert_eq!(judge(r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive\game\bin\win64\cs2.exe", "", false), game("Counter-Strike 2"));
        assert_eq!(judge(r"C:\Program Files\Epic Games\Alan Wake 2\AlanWake2.exe", "", false), game("Alan Wake 2"));
        assert_eq!(judge(r"C:\Users\x\AppData\Local\Roblox\Versions\version-1\RobloxPlayerBeta.exe", "", false), game("Roblox"));
    }

    #[test]
    fn looks_inside_the_frame_of_store_apps() {
        unsafe extern "system" fn proc(h: HWND, m: u32, w: windows::Win32::Foundation::WPARAM, l: LPARAM) -> windows::Win32::Foundation::LRESULT {
            DefWindowProcW(h, m, w, l)
        }
        let (frame, inside) = (w!("ApplicationFrameWindow"), w!("Windows.UI.Core.CoreWindow"));
        unsafe {
            for name in [frame, inside] {
                RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: name, ..Default::default() });
            }
            // Never shown.
            let make = |class, style, parent| CreateWindowExW(WS_EX_TOOLWINDOW, class, w!(""), style, 0, 0, 10, 10, parent, None, None, None).unwrap();
            let outer = make(frame, WS_POPUP, None);
            assert_eq!(content(outer), outer, "a minimised app leaves its frame empty");
            let game = make(inside, WS_CHILD, Some(outer));
            assert_eq!((content(outer), content(game)), (game, game));
            DestroyWindow(outer).unwrap();
        }
        assert_eq!(judge(r"C:\Program Files\WindowsApps\Microsoft.MinecraftUWP_1.1.5.0_x64__8wekyb3d8bbwe\Minecraft.Windows.exe", "", false), game("Minecraft"));
    }

    #[test]
    fn recognises_minecraft_among_java_programs() {
        let java = |title: &str, class: &str| {
            let look = Look { title: title.into(), class: class.into(), fullscreen: false };
            classify(Path::new(r"C:\Users\x\.lunarclient\jre\bin\javaw.exe"), &look, &Settings::default())
        };
        for (title, class) in [
            ("Minecraft 1.21.4 - Singleplayer", "GLFW30"),
            ("Minecraft* 1.20.1 - Multiplayer (3rd-party Server)", "GLFW30"),
            ("Minecraft 1.8.9", "LWJGL"),
            ("Lunar Client 1.8.9 (v2.16)", "LWJGL"),
            ("Badlion Client", "LWJGL"),
            ("Feather Fabric 1.21", "GLFW30"),
            ("LabyMod 4 | 1.21", "GLFW30"),
            ("My mod pack", "GLFW30"),
            ("", "GLFW30"),
            ("Minecraft", "SunAwtFrame"),
        ] {
            assert_eq!(java(title, class), game("Minecraft"), "{title} ({class})");
        }
        for (title, class) in [("Minecraft server", "SunAwtFrame"), ("IntelliJ IDEA", "SunAwtFrame"), ("", "")] {
            assert_eq!(java(title, class), Verdict::No, "{title} ({class})");
        }
        let steam = judge(r"C:\Program Files (x86)\Steam\steamapps\common\Starfarer\jre\bin\java.exe", "", false);
        assert_eq!(steam, game("Starfarer"), "other games are written in Java too");
    }

    #[test]
    fn launchers_and_everyday_programs_are_not_games() {
        for path in [
            r"C:\Program Files (x86)\Steam\steamapps\common\wallpaper_engine\wallpaper64.exe",
            r"C:\Program Files (x86)\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe",
            r"C:\Riot Games\Riot Client\RiotClientServices.exe",
            r"C:\Program Files\Rockstar Games\Launcher\Launcher.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files\VideoLAN\VLC\vlc.exe",
            r"C:\Program Files\Microsoft VS Code\Code.exe",
            r"C:\Program Files\Java\bin\javaw.exe",
        ] {
            assert_eq!(judge(path, "Some window", true), Verdict::No, "{path}");
        }
    }

    #[test]
    fn unknown_fullscreen_programs_are_only_a_maybe() {
        assert_eq!(judge(r"E:\Spiele\MyIndieGame\indie.exe", "", true), Verdict::Maybe("indie".into()));
        assert_eq!(judge(r"E:\Spiele\MyIndieGame\indie.exe", "", false), Verdict::No);
    }

    #[test]
    fn the_users_own_choice_wins() {
        let s = Settings {
            games: vec![Program { exe: "tool.exe".into(), name: "My Game".into() }],
            ignored: vec![Program { exe: "CS2.EXE".into(), name: "x".into() }],
            ..Default::default()
        };
        assert_eq!(classify(Path::new(r"C:\a\Tool.exe"), &Look::default(), &s), game("My Game"));
        assert_eq!(classify(Path::new(r"C:\a\cs2.exe"), &Look { fullscreen: true, ..Default::default() }, &s), Verdict::No);
    }

    #[test]
    fn names_become_safe_file_names() {
        assert_eq!(tidy("CS:GO"), "CS-GO");
        assert_eq!(tidy("  Tom Clancy's Rainbow Six® Siege "), "Tom Clancy's Rainbow Six Siege");
        assert_eq!(tidy("???"), "Clip");
        assert_eq!(tidy("end..."), "end");
    }

    #[test]
    fn stays_with_the_real_window_of_a_game() {
        let (game, message, start_screen) = (1920 * 1080, 420 * 240, 800 * 450);
        assert!(!takes_over(message, game, false));
        assert!(!takes_over(80 * 40, game, true), "nothing worth recording is left");
        assert!(takes_over(game, start_screen, false));
        assert!(takes_over(start_screen, game, true), "the game made a new, smaller window");
        assert!(takes_over(game, game, false), "changed to full screen with a new window");
        assert!(takes_over(1280 * 720, game, true), "an emulator shows the game next to its list");
    }

    #[test]
    fn overlap_is_measured_against_the_game() {
        let r = |l, t, r, b| RECT { left: l, top: t, right: r, bottom: b };
        assert_eq!(overlap(r(0, 0, 1920, 1080), r(0, 0, 960, 540)), 1.0);
        assert_eq!(overlap(r(1920, 0, 3840, 1080), r(0, 0, 1920, 1080)), 0.0);
        assert_eq!(overlap(r(0, 0, 960, 1080), r(0, 0, 1920, 1080)), 0.5);
    }
}
