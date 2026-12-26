//! Which window belongs to a game the person included. The recorder asks before it does anything, and
//! the DLL asks again from the inside. Everything that does not clearly fit is refused.

use std::sync::atomic::{AtomicU16, Ordering::*};

/// What can be seen of a window and its program from outside.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub path: String,
    pub class: String,
    pub title: String,
}

/// One way to recognise a game. An empty class or title fits everything.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    /// A file name such as `game.exe`, or a whole path.
    pub program: String,
    pub class: String,
    /// A part of the title.
    pub title: String,
}

/// Programs that run many other programs, so that their name alone says nothing.
const RUNTIMES: [&str; 8] = ["java.exe", "javaw.exe", "python.exe", "pythonw.exe", "dotnet.exe", "node.exe", "nw.exe", "electron.exe"];

/// Window classes of the two libraries that Java games draw with. A server or launcher has others.
const JAVA_CLASSES: [&str; 2] = ["GLFW30", "LWJGL"];

/// Clients for Minecraft that change the game deeply. Including Minecraft does not include them.
/// Without spaces, because their folders and titles differ in that.
const CLIENTS: [&str; 7] = ["lunarclient", "badlion", "featherclient", "labymod", "solarengine", "solartweaks", "salwyrr"];

pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or_default()
}

pub fn is_runtime(program: &str) -> bool {
    RUNTIMES.iter().any(|r| file_name(program).eq_ignore_ascii_case(r))
}

fn is_java(program: &str) -> bool {
    ["java.exe", "javaw.exe"].iter().any(|r| file_name(program).eq_ignore_ascii_case(r))
}

impl Rule {
    pub fn fits(&self, seen: &Seen) -> bool {
        let program = match self.program.contains('\\') {
            true => &seen.path,
            false => file_name(&seen.path),
        };
        !self.program.is_empty()
            && self.program.to_lowercase() == program.to_lowercase()
            && !belongs_to_windows(&seen.path)
            && (self.class.is_empty() || self.class == seen.class)
            && seen.title.contains(&self.title)
            && (!is_runtime(program) || !self.title.trim().is_empty())
            && (!is_java(program) || JAVA_CLASSES.contains(&seen.class.as_str()) && !self.is_another_client(seen))
    }

    fn is_another_client(&self, seen: &Seen) -> bool {
        let [wanted, path, title] = [&self.title, &seen.path, &seen.title].map(|t| t.to_lowercase().replace(' ', ""));
        CLIENTS.iter().any(|c| !wanted.contains(c) && (path.contains(c) || title.contains(c)))
    }
}

/// The desktop and the parts of Windows are nobody's game.
fn belongs_to_windows(path: &str) -> bool {
    let windows = std::env::var("SystemRoot").unwrap_or(r"C:\Windows".into()).to_lowercase() + "\\";
    path.to_lowercase().starts_with(&windows)
}

/// Text inside the shared memory.
#[repr(C)]
pub struct Text<const N: usize>([AtomicU16; N]);

impl<const N: usize> Text<N> {
    /// False if it is too long. A cut off rule could fit more than it should.
    pub fn set(&self, text: &str) -> bool {
        let mut letters: Vec<u16> = text.encode_utf16().collect();
        let fits = letters.len() < N;
        letters.resize(N, 0);
        self.0.iter().zip(letters).for_each(|(a, l)| a.store(l, Relaxed));
        fits
    }

    pub fn get(&self) -> String {
        let letters: Vec<u16> = self.0.iter().map(|a| a.load(Relaxed)).take_while(|l| *l != 0).collect();
        String::from_utf16_lossy(&letters)
    }
}

/// A `Rule` inside the shared memory.
#[repr(C)]
pub struct SharedRule {
    program: Text<512>,
    class: Text<256>,
    title: Text<256>,
}

impl SharedRule {
    pub fn set(&self, r: &Rule) -> bool {
        // All three are written in any case, so that nothing of an earlier rule stays.
        [self.program.set(&r.program), self.class.set(&r.class), self.title.set(&r.title)] == [true; 3]
    }

    pub fn get(&self) -> Rule {
        Rule { program: self.program.get(), class: self.class.get(), title: self.title.get() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JAVA: &str = r"C:\Users\a\AppData\Local\Packages\runtime\bin\javaw.exe";

    fn rule(program: &str, class: &str, title: &str) -> Rule {
        Rule { program: program.into(), class: class.into(), title: title.into() }
    }

    fn seen(path: &str, class: &str, title: &str) -> Seen {
        Seen { path: path.into(), class: class.into(), title: title.into() }
    }

    #[test]
    fn finds_games_by_name_or_path() {
        let s = seen(r"D:\Games\Some Game\Game.exe", "UnityWndClass", "Some Game");
        assert!(rule("game.exe", "", "").fits(&s));
        assert!(rule(r"d:\games\some game\game.exe", "", "").fits(&s));
        assert!(rule("game.exe", "UnityWndClass", "Some").fits(&s));
        for r in [rule("", "", ""), rule("me.exe", "", ""), rule(r"D:\Other\Game.exe", "", ""), rule("game.exe", "Unity", ""), rule("game.exe", "", "Other")] {
            assert!(!r.fits(&s), "{r:?}");
        }
    }

    #[test]
    fn minecraft_is_not_every_java_program() {
        let r = rule("javaw.exe", "", "Minecraft");
        assert!(r.fits(&seen(JAVA, "GLFW30", "Minecraft* 1.21.4 - Multiplayer (3rd-party Server)")));
        assert!(r.fits(&seen(JAVA, "LWJGL", "Minecraft 1.8.9")));
        assert!(!r.fits(&seen(JAVA, "GLFW30", "Some other game")));
        assert!(!r.fits(&seen(JAVA, "SunAwtFrame", "Minecraft server")));
        assert!(!rule("javaw.exe", "", "").fits(&seen(JAVA, "GLFW30", "Minecraft")), "a runtime needs a title");
        assert!(!rule(JAVA, "GLFW30", " ").fits(&seen(JAVA, "GLFW30", "Minecraft 1")), "with its path as well");
    }

    #[test]
    fn minecraft_is_not_its_other_clients() {
        let (minecraft, lunar) = (rule("javaw.exe", "", "Minecraft"), rule("javaw.exe", "", "Lunar Client"));
        for title in ["Badlion Minecraft Client v4.3.2", "Minecraft 1.8.9 | LabyMod 3.9.40", "Lunar Client 1.21"] {
            assert!(!minecraft.fits(&seen(JAVA, "GLFW30", title)), "{title}");
        }
        let hidden = seen(r"C:\Users\a\.lunarclient\jre\bin\javaw.exe", "GLFW30", "Minecraft 1.21");
        assert!(!minecraft.fits(&hidden));
        assert!(lunar.fits(&seen(&hidden.path, "GLFW30", "Lunar Client 1.21.4 (v2.18)")));
    }

    #[test]
    fn leaves_windows_alone() {
        let path = std::env::var("SystemRoot").unwrap() + r"\explorer.exe";
        assert!(!rule("explorer.exe", "", "").fits(&seen(&path, "CabinetWClass", "")));
    }

    #[test]
    fn shares_rules_whole_or_not_at_all() {
        let shared: SharedRule = unsafe { std::mem::zeroed() };
        assert!(!shared.get().fits(&seen(JAVA, "GLFW30", "Minecraft")), "an empty rule fits nothing");
        let r = rule("javaw.exe", "GLFW30", "我的世界");
        assert!(shared.set(&r));
        assert_eq!(shared.get(), r);
        assert!(!shared.set(&rule("a.exe", "", &"x".repeat(256))));
        assert!(shared.set(&rule("b.exe", "", "")));
        assert_eq!(shared.get(), rule("b.exe", "", ""));
    }
}
