//! Small Windows jobs: known folders, clipboard, Recycle Bin, drag and drop, starting with Windows.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{w, Result, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, E_FAIL, HANDLE, HWND};
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0.cast()));
        path
    }
}

/// Paths the way old Windows functions want them: each ends with a zero, the list with another.
fn path_list(paths: &[PathBuf]) -> Vec<u16> {
    paths.iter().flat_map(|p| p.as_os_str().encode_wide().chain([0])).chain([0]).collect()
}

/// Moves files to the Recycle Bin. Windows asks first if a drive has none.
pub fn recycle(paths: &[PathBuf]) -> std::io::Result<()> {
    let list = path_list(paths);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(list.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_NOERRORUI.0 | FOF_WANTNUKEWARNING.0) as u16,
        ..Default::default()
    };
    match unsafe { SHFileOperationW(&mut op) } {
        0 if !op.fAnyOperationsAborted.as_bool() => Ok(()),
        0 => Err(std::io::Error::other("Nothing was deleted")),
        _ => Err(std::io::Error::other("Windows could not delete the file. Is it open in another program?")),
    }
}

/// Deletes files for good, without the Recycle Bin. What can be deleted is, even if something fails.
pub fn erase(paths: &[PathBuf]) -> std::io::Result<()> {
    let failed = paths.iter().filter(|p| std::fs::remove_file(p).is_err() && p.exists()).count();
    if failed == 0 { Ok(()) } else { Err(std::io::Error::other("Windows could not delete the file. Is it open in another program?")) }
}

/// Windows' own identifiers for files. Freed when dropped.
struct Items(Vec<*mut ITEMIDLIST>);

impl Items {
    fn new(paths: &[PathBuf]) -> Result<Items> {
        let mut items = Items(Vec::new());
        for p in paths {
            let mut id = std::ptr::null_mut();
            unsafe { SHParseDisplayName(&HSTRING::from(p.as_os_str()), None, &mut id, 0, None)? };
            items.0.push(id);
        }
        Ok(items)
    }
}

impl Drop for Items {
    fn drop(&mut self) {
        for id in &self.0 {
            unsafe { CoTaskMemFree(Some(id.cast())) };
        }
    }
}

pub fn show_in_folder(path: &Path) -> Result<()> {
    let item = Items::new(&[path.to_path_buf()])?;
    if crate::unseen() {
        return Ok(());
    }
    unsafe { SHOpenFolderAndSelectItems(item.0[0], None, 0) }
}

pub fn open_folder(path: &Path) {
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL) };
}

/// Opens a web page in the user's browser. Anything that is not https is refused.
pub fn open_url(url: &str) {
    if url.starts_with("https://") && !crate::unseen() {
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
    }
}

fn set_clipboard(format: u32, data: &[u8]) -> Result<()> {
    // The clipboard belongs to whoever works on this computer while the tests run.
    if crate::unseen() {
        return Ok(());
    }
    unsafe {
        let mut tries = 0;
        // Another program may be using the clipboard for a moment.
        while let Err(e) = OpenClipboard(None) {
            tries += 1;
            if tries == 10 {
                return Err(e);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let put = || -> Result<()> {
            EmptyClipboard()?;
            let mem = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
            let p = GlobalLock(mem);
            if p.is_null() {
                return Err(E_FAIL.into());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p.cast(), data.len());
            let _ = GlobalUnlock(mem);
            SetClipboardData(format, Some(HANDLE(mem.0)))?;
            Ok(())
        };
        let r = put();
        let _ = CloseClipboard();
        r
    }
}

pub fn copy_text(text: &str) -> Result<()> {
    let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    set_clipboard(CF_UNICODETEXT.0 as u32, &bytes)
}

/// Puts files on the clipboard, ready to paste into Discord or a folder.
pub fn copy_files(paths: &[PathBuf]) -> Result<()> {
    let head = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    let mut data = unsafe { std::slice::from_raw_parts((&raw const head).cast::<u8>(), size_of::<DROPFILES>()) }.to_vec();
    data.extend(path_list(paths).into_iter().flat_map(u16::to_le_bytes));
    set_clipboard(CF_HDROP.0 as u32, &data)
}

/// Lets the user drop files into another program. Must run on the window's thread while the mouse
/// button is down; returns when it is released.
pub fn drag_files(window: HWND, paths: &[PathBuf]) -> Result<()> {
    unsafe {
        let items = Items::new(paths)?;
        let ids: Vec<*const ITEMIDLIST> = items.0.iter().map(|p| p.cast_const()).collect();
        let data: IDataObject = SHCreateDataObject(None, Some(&ids), None)?;
        SHDoDragDrop(Some(window), &data, None, DROPEFFECT_COPY)?;
        Ok(())
    }
}

/// Adds or removes Cliper from the programs that start with Windows, for this user only.
pub fn set_autostart(on: bool) {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = w!("Cliper");
    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return };
            let v: Vec<u16> = format!("\"{}\" --hidden", exe.display()).encode_utf16().chain([0]).collect();
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_SZ.0, Some(v.as_ptr().cast()), size_of_val(&v[..]) as u32);
        } else if RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_ANY, None, None, None) == ERROR_SUCCESS {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name);
        }
    }
}

/// Local time as year, month, day, hour, minute, second.
pub fn local_time() -> [u16; 6] {
    let t = unsafe { GetLocalTime() };
    [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond]
}

/// Converts local time to milliseconds since 1970.
pub fn to_unix_ms(t: [u16; 6]) -> Option<i64> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    let local = SYSTEMTIME { wYear: t[0], wMonth: t[1], wDay: t[2], wHour: t[3], wMinute: t[4], wSecond: t[5], ..Default::default() };
    let (mut utc, mut file) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut file).ok()?;
    }
    let ticks = (file.dwHighDateTime as i64) << 32 | file.dwLowDateTime as i64;
    Some(ticks / 10_000 - 11_644_473_600_000)
}

/// The reverse of `to_unix_ms`.
pub fn from_unix_ms(ms: i64) -> [u16; 6] {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    let ticks = (ms + 11_644_473_600_000) * 10_000;
    let file = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut t) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut t);
    }
    [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond]
}

/// Milliseconds since 1970.
pub fn unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// What a program calls itself, from its version information.
pub fn product_name(exe: &Path) -> Option<String> {
    use windows::Win32::Storage::FileSystem::*;
    unsafe {
        let path = HSTRING::from(exe.as_os_str());
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        if !VerQueryValueW(data.as_ptr().cast(), w!("\\VarFileInfo\\Translation"), &mut p, &mut n).as_bool() || n < 4 {
            return None;
        }
        let lang = p.cast::<u16>();
        let (a, b) = (*lang, *lang.add(1));
        for field in ["ProductName", "FileDescription"] {
            let q = HSTRING::from(format!("\\StringFileInfo\\{a:04x}{b:04x}\\{field}"));
            if VerQueryValueW(data.as_ptr().cast(), &q, &mut p, &mut n).as_bool() && n > 1 {
                let s = cliper_engine::gpu::wide(std::slice::from_raw_parts(p.cast(), n as usize));
                let s = s.trim();
                if !s.is_empty() {
                    return Some(s.to_string());
                }
            }
        }
        None
    }
}

/// The raw window handle in the type our `windows` version uses.
pub fn hwnd(window: &tauri::WebviewWindow) -> Option<HWND> {
    window.hwnd().ok().map(|h| HWND(h.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erased_files_are_gone_even_if_one_is_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join("cliper-tests").join("erase");
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| dir.join(n)).collect();
        for f in &files {
            std::fs::write(f, "x").unwrap();
        }
        let used = std::fs::OpenOptions::new().read(true).share_mode(1).open(&files[1]).unwrap();
        assert!(erase(&files).is_err());
        assert_eq!(files.iter().map(|f| f.exists()).collect::<Vec<_>>(), [false, true, false]);
        drop(used);
        erase(&files).unwrap();
        assert!(!files[1].exists());
    }

    #[test]
    fn local_time_survives_the_round_trip() {
        let now = unix_ms();
        let there = to_unix_ms(local_time()).unwrap();
        assert!((now - there).abs() < 2000, "{now} {there}");
        assert_eq!(to_unix_ms([2026, 13, 1, 0, 0, 0]), None);
        for t in [[2026, 1, 31, 21, 4, 33], [2026, 7, 1, 0, 0, 0]] {
            assert_eq!(from_unix_ms(to_unix_ms(t).unwrap()), t);
        }
    }

    /// A window station has its own clipboard, so the one of the user stays untouched.
    #[test]
    fn copied_files_and_texts_can_be_pasted() {
        use windows::Win32::System::DataExchange::GetClipboardData;
        use windows::Win32::System::StationsAndDesktops::*;
        let read = |format: u32| unsafe {
            OpenClipboard(None).unwrap();
            let h = GetClipboardData(format).unwrap();
            let text = if format == CF_HDROP.0 as u32 {
                let drop = HDROP(h.0);
                let mut name = [0u16; 512];
                let count = DragQueryFileW(drop, u32::MAX, None);
                (0..count).map(|i| { let n = DragQueryFileW(drop, i, Some(&mut name)); String::from_utf16_lossy(&name[..n as usize]) }).collect::<Vec<_>>().join("|")
            } else {
                PCWSTR(h.0.cast()).to_string().unwrap()
            };
            CloseClipboard().unwrap();
            text
        };
        unsafe {
            let before = GetProcessWindowStation().unwrap();
            let own = CreateWindowStationW(None, 0, 0x37F, None).unwrap();
            SetProcessWindowStation(own).unwrap();
            let files: [PathBuf; 2] = [r"C:\Clips\Rust – 1.mp4".into(), r"C:\Clips\2.mp4".into()];
            copy_files(&files).unwrap();
            assert_eq!(read(CF_HDROP.0 as u32), r"C:\Clips\Rust – 1.mp4|C:\Clips\2.mp4");
            copy_text("https://example.com/ü").unwrap();
            assert_eq!(read(CF_UNICODETEXT.0 as u32), "https://example.com/ü");
            SetProcessWindowStation(before).unwrap();
            let _ = CloseWindowStation(own);
        }
    }

    #[test]
    fn old_style_path_lists_end_with_two_zeros() {
        let l = path_list(&["a".into(), "b".into()]);
        assert_eq!(l, [97, 0, 98, 0, 0]);
    }
}
