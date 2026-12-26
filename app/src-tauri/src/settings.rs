//! Everything the user can choose, stored as one readable JSON file.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A program the user marked as a game, or as not a game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub exe: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Set once the first-run screen is finished.
    pub ready: bool,
    pub folder: PathBuf,
    pub level: String,
    /// The level was not picked by hand, so the speed test may change it.
    pub auto_level: bool,
    /// Average Mbit/s of the picture. `None` is the usual one of the level.
    pub bitrate: Option<u32>,
    pub buffer_secs: u32,
    pub only_games: bool,
    /// Used when recording is not tied to a game. `None` is the main screen.
    pub screen: Option<String>,
    pub games: Vec<Program>,
    pub ignored: Vec<Program>,
    pub pause_on_battery: bool,
    pub allow_software: bool,
    /// Record the games below through the hook.
    #[cfg(feature = "game-hook")]
    pub hook: bool,
    #[cfg(feature = "game-hook")]
    pub hook_games: Vec<cliper_engine::direct::Included>,
    /// The kind of graphics chip these games run on, see `gpu::prefer`. Set by Cliper itself.
    #[cfg(feature = "game-hook")]
    pub hook_chip: Option<u32>,
    pub mic: bool,
    pub mic_device: Option<String>,
    pub mic_gain: f32,
    /// `everything`, `game` for nothing but the game, or `separate` tracks for the game and the rest.
    pub sound_source: String,
    pub save_key: String,
    pub record_key: String,
    pub mute_key: String,
    pub sound: bool,
    pub toast: bool,
    pub autostart: bool,
    pub theme: String,
    pub link_hours: u32,
    pub visibility: String,
    pub discord_mb: f64,
    /// Cut to the frame by re-encoding instead of copying from the nearest keyframe.
    pub exact_cuts: bool,
    /// Deleted clips skip the Recycle Bin.
    pub delete_forever: bool,
    pub window: Window,
}

/// Size of the dashboard when it was last closed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ready: false,
            folder: PathBuf::new(),
            level: "light".into(),
            auto_level: true,
            bitrate: None,
            buffer_secs: 30,
            only_games: true,
            screen: None,
            games: Vec::new(),
            ignored: Vec::new(),
            pause_on_battery: false,
            allow_software: false,
            #[cfg(feature = "game-hook")]
            hook: false,
            #[cfg(feature = "game-hook")]
            hook_games: Vec::new(),
            #[cfg(feature = "game-hook")]
            hook_chip: None,
            mic: false,
            mic_device: None,
            mic_gain: 1.0,
            sound_source: "everything".into(),
            save_key: "F8".into(),
            record_key: "Ctrl+F8".into(),
            mute_key: "Alt+F8".into(),
            sound: true,
            toast: true,
            autostart: false,
            theme: "dark".into(),
            link_hours: 72,
            visibility: "unlisted".into(),
            discord_mb: 20.0,
            exact_cuts: false,
            delete_forever: true,
            window: Window { width: 1240.0, height: 780.0, maximized: false },
        }
    }
}

fn one_of(value: &mut String, allowed: &[&str]) {
    if !allowed.contains(&value.as_str()) {
        *value = allowed[0].into();
    }
}

impl Settings {
    /// Reads the file. A missing or damaged one gives the defaults instead of an error.
    pub fn load(file: &Path, default_folder: &Path) -> Settings {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let mut s: Settings = serde_json::from_str(&text).unwrap_or_default();
        if s.folder.as_os_str().is_empty() {
            s.folder = default_folder.to_path_buf();
        }
        s.tidy();
        s
    }

    /// Brings values from outside into their valid range.
    pub fn tidy(&mut self) {
        one_of(&mut self.level, &["light", "balanced", "high"]);
        one_of(&mut self.theme, &["dark", "light", "system"]);
        one_of(&mut self.visibility, &["unlisted", "private", "public"]);
        one_of(&mut self.sound_source, &["everything", "game", "separate"]);
        self.buffer_secs = self.buffer_secs.clamp(5, 1200);
        self.bitrate = self.bitrate.map(|b| b.clamp(3, 60));
        self.mic_gain = if self.mic_gain.is_finite() { self.mic_gain.clamp(0.0, 4.0) } else { 1.0 };
        self.discord_mb = if self.discord_mb.is_finite() { self.discord_mb.clamp(1.0, 2000.0) } else { 20.0 };
        if ![1, 12, 24, 72].contains(&self.link_hours) {
            self.link_hours = 72;
        }
    }

    /// Writes a new file next to the old one and swaps them, so a crash never leaves half a file.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        let draft = file.with_extension("json.new");
        std::fs::write(&draft, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&draft, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_and_damaged_files_still_load() {
        let dir = std::env::temp_dir().join("cliper-settings-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        std::fs::write(&file, r#"{"bufferSecs": 60, "level": "ultra", "somethingOld": 1}"#).unwrap();
        let s = Settings::load(&file, Path::new("C:/Clips"));
        assert_eq!((s.buffer_secs, s.level.as_str(), s.save_key.as_str()), (60, "light", "F8"));
        assert_eq!((s.folder.as_path(), s.bitrate), (Path::new("C:/Clips"), None));
        std::fs::write(&file, r#"{"bitrate": 900}"#).unwrap();
        assert_eq!(Settings::load(&file, Path::new("C:/Clips")).bitrate, Some(60));
        std::fs::write(&file, "{ broken").unwrap();
        assert_eq!(Settings::load(&file, Path::new("C:/Clips")).buffer_secs, 30);
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file, Path::new("D:/Other")), s);
    }
}
