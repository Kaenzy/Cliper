//! The games the person included, and how a window is matched with them.

use crate::enter::Handle;
use cliper_hook_link::{look_at, Reason, Rule, Seen};
use serde::{Deserialize, Serialize};
use windows::core::PWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

/// One game, as the settings store it. A window belongs to it if one of the programs fits and, where
/// given, one of the classes and one of the titles.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Included {
    pub name: String,
    /// File names such as `game.exe`, or whole paths.
    pub programs: Vec<String>,
    pub classes: Vec<String>,
    /// Parts of the window's title.
    pub titles: Vec<String>,
    /// The person was told about anti-cheat files next to the game and included it all the same.
    pub anti_cheat: bool,
}

impl Included {
    /// The rule that fits this window. With several, the one with the longest title.
    pub(crate) fn rule_for(&self, seen: &Seen) -> Option<Rule> {
        let or_any = |list: &[String]| if list.is_empty() { vec![String::new()] } else { list.to_vec() };
        let (classes, titles) = (or_any(&self.classes), or_any(&self.titles));
        let rules = self.programs.iter().flat_map(|p| {
            classes.iter().flat_map(|c| titles.iter().map(|t| Rule { program: p.clone(), class: c.clone(), title: t.clone() }))
        });
        rules.filter(|r| r.fits(seen)).max_by_key(|r| r.title.len())
    }
}

/// Process and thread of a window.
pub(crate) fn owner(window: HWND) -> (u32, u32) {
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    (process, thread)
}

/// Asks Windows about a window and its program. Does not touch the program itself.
pub(crate) fn look(window: HWND) -> Option<Seen> {
    unsafe {
        let p = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, owner(window).0).ok()?);
        let mut path = [0; 1024];
        let mut n = path.len() as u32;
        QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n).ok()?;
        Some(look_at(window, String::from_utf16_lossy(&path[..n as usize])))
    }
}

/// The entry this window belongs to. Does not touch the game.
pub fn find(window: isize, list: &[Included]) -> Result<Included, Reason> {
    let seen = look(HWND(window as _)).ok_or(Reason::NotIncluded)?;
    list.iter().find(|g| g.rule_for(&seen).is_some()).cloned().ok_or(Reason::NotIncluded)
}
