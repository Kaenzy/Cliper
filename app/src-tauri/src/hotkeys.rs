//! System-wide hotkeys through Windows' own mechanism, which works in games, needs no admin rights
//! and does not watch what is typed.

use std::sync::{mpsc, Mutex};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Save,
    Record,
    Mute,
}

const ACTIONS: [Action; 3] = [Action::Save, Action::Record, Action::Mute];

type Request = ([String; 3], mpsc::Sender<[bool; 3]>);

pub struct Hotkeys {
    thread: u32,
    requests: &'static Mutex<Option<Request>>,
}

impl Hotkeys {
    pub fn start(on: impl Fn(Action) + Send + 'static) -> Hotkeys {
        let requests: &'static Mutex<Option<Request>> = Box::leak(Box::default());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || unsafe {
            let mut m = MSG::default();
            // Creates the message queue before anyone posts to it.
            let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
            let _ = tx.send(GetCurrentThreadId());
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                if m.message == WM_HOTKEY {
                    if let Some(a) = ACTIONS.get(m.wParam.0) {
                        on(*a);
                    }
                } else if m.message == WM_APP {
                    if let Some((keys, reply)) = requests.lock().unwrap().take() {
                        let _ = reply.send(register(&keys));
                    }
                }
            }
        });
        Hotkeys { thread: rx.recv().unwrap_or(0), requests }
    }

    /// Replaces all hotkeys. The result says which ones work; the others are taken by a different
    /// program. An empty name turns a hotkey off.
    pub fn set(&self, keys: [String; 3]) -> [bool; 3] {
        let (tx, rx) = mpsc::channel();
        *self.requests.lock().unwrap() = Some((keys, tx));
        let _ = unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
        rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or([false; 3])
    }
}

unsafe fn register(keys: &[String; 3]) -> [bool; 3] {
    std::array::from_fn(|i| {
        let _ = UnregisterHotKey(None, i as i32);
        i
    })
    .map(|i: usize| {
        keys[i].is_empty()
            || parse(&keys[i]).is_some_and(|(mods, key)| RegisterHotKey(None, i as i32, mods | MOD_NOREPEAT, key as u32).is_ok())
    })
}

/// Understands names such as `F8`, `Ctrl+Shift+S` or `Alt+Insert`.
pub fn parse(name: &str) -> Option<(HOT_KEY_MODIFIERS, u16)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut parts: Vec<&str> = name.split('+').collect();
    let key = parts.pop()?;
    for p in parts {
        mods |= match p {
            "Ctrl" => MOD_CONTROL,
            "Alt" => MOD_ALT,
            "Shift" => MOD_SHIFT,
            _ => return None,
        };
    }
    let vk = match key.as_bytes() {
        [c @ (b'A'..=b'Z' | b'0'..=b'9')] => {
            // A plain letter would stop working everywhere else.
            if !mods.contains(MOD_CONTROL) && !mods.contains(MOD_ALT) {
                return None;
            }
            *c as u16
        }
        [b'F', rest @ ..] if !rest.is_empty() => {
            let n: u16 = std::str::from_utf8(rest).ok()?.parse().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            VK_F1.0 + n - 1
        }
        [b'N', b'u', b'm', d @ b'0'..=b'9'] => VK_NUMPAD0.0 + (d - b'0') as u16,
        _ => {
            const NAMED: [(&str, VIRTUAL_KEY); 13] = [
                ("Insert", VK_INSERT),
                ("Delete", VK_DELETE),
                ("Home", VK_HOME),
                ("End", VK_END),
                ("PageUp", VK_PRIOR),
                ("PageDown", VK_NEXT),
                ("Left", VK_LEFT),
                ("Right", VK_RIGHT),
                ("Up", VK_UP),
                ("Down", VK_DOWN),
                ("Pause", VK_PAUSE),
                ("ScrollLock", VK_SCROLL),
                ("PrintScreen", VK_SNAPSHOT),
            ];
            NAMED.iter().find(|(n, _)| *n == key)?.1 .0
        }
    };
    Some((mods, vk))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_key_names() {
        assert_eq!(parse("F8"), Some((HOT_KEY_MODIFIERS(0), VK_F8.0)));
        assert_eq!(parse("Ctrl+Shift+S"), Some((MOD_CONTROL | MOD_SHIFT, b'S' as u16)));
        assert_eq!(parse("Alt+Num5"), Some((MOD_ALT, VK_NUMPAD5.0)));
        assert_eq!(parse("Insert"), Some((HOT_KEY_MODIFIERS(0), VK_INSERT.0)));
        for bad in ["S", "Shift+S", "", "F0", "F25", "Ctrl+", "Hyper+F1"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
