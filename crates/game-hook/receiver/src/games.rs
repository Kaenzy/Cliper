//! What the person can include: games from the list, programs that are open, and files.

use crate::caution::{anti_cheat, cautions};
use crate::included::{look, owner, Included};
use cliper_hook_link::{file_name, is_runtime, Seen};
use serde::Serialize;
use std::path::Path;
use std::sync::OnceLock;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Comes from Medal's list of games. See `games/make.py`.
const LIST: &str = include_str!("../../games/games.tsv");

/// Something to include. The person has to agree to every caution first.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Candidate {
    pub game: Included,
    /// Tells entries with the same name apart.
    pub detail: String,
    pub cautions: Vec<String>,
}

struct Known {
    game: Included,
    /// Medal only records the window or screen of this game.
    no_hook: bool,
    lower: String,
}

fn known() -> &'static [Known] {
    static KNOWN: OnceLock<Vec<Known>> = OnceLock::new();
    KNOWN.get_or_init(|| LIST.lines().map(read).collect())
}

fn read(line: &str) -> Known {
    let mut fields = line.split('\t');
    let mut next = || fields.next().unwrap_or_default();
    let several = |s: &str| s.split('¦').filter(|v| !v.is_empty()).map(String::from).collect::<Vec<_>>();
    let name = next().to_string();
    let programs = several(next()).iter().map(|p| format!("{p}.exe")).collect();
    let no_hook = next() == "w";
    let (classes, titles) = (several(next()), several(next()));
    Known { lower: name.to_lowercase(), game: Included { name, programs, classes, titles, anti_cheat: false }, no_hook }
}

/// Looks for a name or a program, the best matches first.
pub fn search(text: &str, most: usize) -> Vec<Candidate> {
    let text = text.trim().to_lowercase();
    if text.is_empty() {
        return Vec::new();
    }
    let rank = |k: &Known| -> Option<u8> {
        let word = || k.lower.match_indices(&text).any(|(i, _)| !k.lower[..i].ends_with(char::is_alphanumeric));
        let programs = || k.game.programs.iter().map(|p| p.to_lowercase());
        match () {
            _ if k.lower == text => Some(0),
            _ if programs().any(|p| p == text || p.trim_end_matches(".exe") == text) => Some(1),
            _ if k.lower.starts_with(&text) => Some(2),
            _ if word() => Some(3),
            _ if programs().any(|p| p.starts_with(&text)) => Some(4),
            _ if k.lower.contains(&text) => Some(5),
            _ => None,
        }
    };
    let mut found: Vec<_> = known().iter().filter_map(|k| Some((rank(k)?, k))).collect();
    // The list's own order stays within a rank: well-known games come first there.
    found.sort_by_key(|(r, _)| *r);
    let candidate = |k: &Known| Candidate { game: k.game.clone(), detail: k.game.programs.join(", "), cautions: cautions(&k.game, None, k.no_hook) };
    found.iter().take(most).map(|(_, k)| candidate(k)).collect()
}

/// The entry that describes a window best, if the list knows it.
fn recognise(seen: &Seen) -> Option<&'static Known> {
    let fitting = known().iter().rev().filter_map(|k| Some((k.game.rule_for(seen)?.title.len(), k)));
    fitting.max_by_key(|(length, _)| *length).map(|(_, k)| k)
}

fn describe(seen: &Seen) -> Candidate {
    let known = recognise(seen);
    let program = file_name(&seen.path).to_string();
    let mut game = known.map(|k| k.game.clone()).unwrap_or_else(|| {
        // Many programs share a runtime, so only the title tells which one this is.
        let titles = if is_runtime(&program) { vec![without_version(&seen.title)] } else { Vec::new() };
        let programs = vec![if is_runtime(&program) { program.clone() } else { seen.path.clone() }];
        Included { name: without_version(&seen.title), programs, classes: Vec::new(), titles, anti_cheat: false }
    });
    let path = Path::new(&seen.path);
    let cautions = cautions(&game, Some(path), known.is_some_and(|k| k.no_hook));
    // Only takes effect once the person agreed to the cautions and the game is on their list.
    game.anti_cheat = anti_cheat(path).is_some();
    Candidate { game, detail: program, cautions }
}

/// "Game 1.21.4 - Level 3" becomes "Game", so that the entry still fits after an update.
fn without_version(title: &str) -> String {
    let short = title.split(|c: char| c.is_ascii_digit()).next().unwrap_or_default();
    let short = short.trim_end_matches(|c: char| !c.is_alphanumeric()).trim_end_matches(" v").trim();
    if short.chars().count() < 3 { title.trim().into() } else { short.into() }
}

/// The programs that have a window open at the moment.
pub fn running() -> Vec<Candidate> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<Candidate>);
        let normal = IsWindowVisible(window).as_bool() && GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0;
        if normal && owner(window).0 != std::process::id() {
            if let Some(seen) = look(window).filter(|s| !s.title.trim().is_empty()) {
                let c = describe(&seen);
                // Leaves out what could never be recorded this way, such as parts of Windows.
                if c.game.rule_for(&seen).is_some() && !list.iter().any(|o| o.game == c.game) {
                    list.push(c);
                }
            }
        }
        true.into()
    }
    let mut list: Vec<Candidate> = Vec::new();
    let _ = unsafe { EnumWindows(Some(each), LPARAM((&raw mut list) as isize)) };
    list.sort_by_key(|c| c.game.name.to_lowercase());
    list
}

/// A program chosen as a file.
pub fn from_file(path: &Path) -> Result<Candidate, &'static str> {
    let text = path.to_string_lossy().to_string();
    if is_runtime(&text) {
        return Err("Many programs run through this file. Start the game and pick it from the open programs.");
    }
    let name = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let game = Included { name, programs: vec![text.clone()], anti_cheat: anti_cheat(path).is_some(), ..Default::default() };
    if game.rule_for(&Seen { path: text, ..Default::default() }).is_none() {
        return Err("This is a part of Windows and not a game.");
    }
    Ok(Candidate { cautions: cautions(&game, Some(path), false), detail: path.display().to_string(), game })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(path: &str, class: &str, title: &str) -> Seen {
        Seen { path: path.into(), class: class.into(), title: title.into() }
    }

    fn first(text: &str) -> Included {
        search(text, 50).remove(0).game
    }

    #[test]
    fn reads_the_whole_list() {
        assert!(known().len() > 6000);
        for k in known() {
            assert!(!k.game.name.is_empty() && !k.game.programs.is_empty(), "{:?}", k.game);
            assert!(k.game.programs.iter().all(|p| !is_runtime(p)) || !k.game.titles.is_empty(), "{:?}", k.game);
        }
        assert!(known().iter().filter(|k| k.no_hook).count() > 100);
    }

    #[test]
    fn finds_minecraft_by_name_and_by_java() {
        for text in ["minecraft", " Minecraft ", "javaw", "java", "java.exe"] {
            let g = first(text);
            assert_eq!((g.name.as_str(), &g.titles[..]), ("Minecraft", &["Minecraft".to_string()][..]), "{text}");
        }
        assert_eq!(first("lunar").titles, ["Lunar Client"]);
        assert!(search("", 50).is_empty() && search("no such game at all", 50).is_empty());
        assert_eq!(search("a", 20).len(), 20);
    }

    #[test]
    fn recognises_what_is_open() {
        let java = r"C:\x\javaw.exe";
        for (title, name) in [("Minecraft* 1.21.4", "Minecraft"), ("Lunar Client 1.8.9 (v2)", "Lunar Client (Minecraft)"), ("Badlion Minecraft Client v4", "Badlion (Minecraft)"), ("RLCraft 2.9", "RLCraft (Minecraft)")] {
            assert_eq!(describe(&seen(java, "GLFW30", title)).game.name, name);
        }
        let own = describe(&seen(java, "GLFW30", "My Little Game v0.3 - Level 2")).game;
        assert_eq!((own.name.as_str(), own.programs[0].as_str(), own.titles[0].as_str()), ("My Little Game", "javaw.exe", "My Little Game"));
        assert!(own.rule_for(&seen(java, "GLFW30", "My Little Game v0.4")).is_some());
        assert!(own.rule_for(&seen(java, "GLFW30", "Minecraft 1.21")).is_none());
        let unknown = describe(&seen(r"D:\Own\thing_made_at_home.exe", "X", "2048")).game;
        assert_eq!((unknown.name.as_str(), unknown.programs[0].as_str()), ("2048", r"D:\Own\thing_made_at_home.exe"));
    }

    #[test]
    fn refuses_files_that_say_nothing() {
        assert!(from_file(Path::new(r"C:\Java\bin\javaw.exe")).is_err());
        assert!(from_file(&Path::new(&std::env::var("SystemRoot").unwrap()).join("notepad.exe")).is_err());
        assert_eq!(from_file(Path::new(r"D:\Own\a.exe")).unwrap().game.programs, [r"D:\Own\a.exe"]);
    }
}
