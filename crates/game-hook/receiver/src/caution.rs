//! What a person should know before they include a game. Only looks at files and names.

use crate::Included;
use std::path::Path;

/// Beginnings of file and folder names that anti-cheats leave next to a game.
const SIGNS: &[(&str, &str)] = &[
    ("easyanticheat", "EasyAntiCheat"),
    ("start_protected_game", "EasyAntiCheat"),
    ("battleye", "BattlEye"),
    ("beservice", "BattlEye"),
    ("beclient", "BattlEye"),
    ("eaanticheat", "EA anti-cheat"),
    ("anticheatexpert", "AntiCheatExpert"),
    ("gameguard", "nProtect GameGuard"),
    ("xigncode", "XIGNCODE3"),
    ("punkbuster", "PunkBuster"),
    ("pbsvc", "PunkBuster"),
    ("equ8", "EQU8"),
    ("faceit", "FACEIT"),
    ("mhyprot", "the anti-cheat of HoYoverse"),
    ("hoyokprotect", "the anti-cheat of HoYoverse"),
];

/// Folders that hold many games or programs. What lies there says nothing about this one.
const SHARED: &[&str] = &["common", "steamapps", "epic games", "xboxgames", "games", "program files", "program files (x86)", "local", "roaming", "programs", "desktop", "downloads"];

/// The anti-cheat whose files lie next to this program or in the folders above it. There are others
/// that cannot be seen this way.
pub fn anti_cheat(program: &Path) -> Option<&'static str> {
    // Its anti-cheat is installed elsewhere, once for all games of this company.
    if program.to_string_lossy().to_lowercase().contains("\\riot games\\") {
        return Some("Riot Vanguard");
    }
    // Unreal games keep their program three folders below the game's own.
    let own = |d: &&Path| d.file_name().is_some_and(|n| !SHARED.contains(&n.to_string_lossy().to_lowercase().as_str()));
    program.ancestors().skip(1).take(5).take_while(own).find_map(|folder| {
        let names = std::fs::read_dir(folder).ok()?.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase());
        names.filter_map(|n| sign(&n)).next()
    })
}

fn sign(name: &str) -> Option<&'static str> {
    if name.ends_with("_be.exe") {
        return Some("BattlEye");
    }
    let known = SIGNS.iter().find(|(s, _)| name.starts_with(s)).map(|(_, n)| *n);
    known.or_else(|| ["anticheat", "anti-cheat", "anti_cheat"].iter().any(|s| name.contains(s)).then_some("an anti-cheat"))
}

pub(crate) fn cautions(game: &Included, program: Option<&Path>, no_hook: bool) -> Vec<String> {
    let mut list = Vec::new();
    if let Some(name) = program.and_then(anti_cheat) {
        list.push(format!("Files of {name} were found next to this game. A hook can get your account banned there."));
    }
    if no_hook {
        list.push("Medal records this game without a hook. The reason is not known, so there may be a problem with it.".into());
    }
    let names = |client: &str| game.name.to_lowercase().contains(client) || game.titles.iter().any(|t| t.to_lowercase().contains(client));
    if names("lunar") {
        list.push("Lunar Client has a hook of its own. Players reported black pictures and crashes when OBS recorded it in a similar way.".into());
    }
    if names("badlion") {
        list.push("Badlion changes the game itself. Some players reported crashes when OBS recorded it in a similar way.".into());
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_anti_cheats_next_to_a_game() {
        let root = std::env::temp_dir().join(format!("cliper-hook-caution-{}", std::process::id()));
        for (extra, program, expected) in [
            ("one/EasyAntiCheat/x", "one/Game/Binaries/Win64/game.exe", Some("EasyAntiCheat")),
            ("two/BEService_x64.exe", "two/game.exe", Some("BattlEye")),
            ("three/game_BE.exe", "three/game.exe", Some("BattlEye")),
            ("four/OwnAntiCheat.dll", "four/game.exe", Some("an anti-cheat")),
            ("five/readme.txt", "five/game.exe", None),
            // Belongs to another game in the same library.
            ("common/EasyAntiCheat/x", "common/six/game.exe", None),
        ] {
            let (extra, program) = (root.join(extra), root.join(program));
            std::fs::create_dir_all(extra.parent().unwrap()).unwrap();
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::write(&extra, "").unwrap();
            assert_eq!(anti_cheat(&program), expected, "{}", program.display());
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(anti_cheat(Path::new(r"C:\Riot Games\VALORANT\live\x.exe")), Some("Riot Vanguard"));
        assert_eq!(anti_cheat(Path::new(r"Z:\missing\x.exe")), None);
    }

    #[test]
    fn warns_about_what_is_known() {
        let game = |name: &str| Included { name: name.into(), ..Default::default() };
        assert!(cautions(&game("Minecraft"), None, false).is_empty());
        assert_eq!(cautions(&game("Roblox"), None, true).len(), 1);
        assert_eq!(cautions(&game("Lunar Client (Minecraft)"), None, false).len(), 1);
        assert_eq!(cautions(&game("Badlion (Minecraft)"), None, true).len(), 2);
    }
}
