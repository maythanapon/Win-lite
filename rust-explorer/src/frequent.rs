//! Folders Windows Explorer lists as frequently used, for the sidebar.

use crate::model::{is_quick_access_pinned, pin_quick_access};

/// Frequent folders worth showing below the pinned ones: each once, none already pinned.
pub fn unpinned_frequent(
    pinned: &[(String, String)],
    frequent: &[(String, String)],
) -> Vec<(String, String)> {
    let mut shown = Vec::new();
    for (name, path) in frequent {
        if !is_quick_access_pinned(pinned, path) {
            // Skips a path that is already in `shown`.
            pin_quick_access(&mut shown, Some(name), path);
        }
    }
    shown
}

#[cfg(windows)]
pub mod win {
    use crate::nav::maybe_extended_path;
    use crate::undo::win::{take_pwstr, to_wide, ComScope};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::core::{Interface, GUID, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, IEnumShellItems, IShellItem, IShellItem2, SHCreateItemFromParsingName,
        SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

    /// `lparam` owns a `Box<Vec<(String, String)>>` of names and paths.
    pub const WM_EXPLORER_FREQUENT_READY: u32 = WM_APP + 17;

    /// The list behind "Quick access" in Windows Explorer: pinned and frequent folders.
    const FREQUENT_FOLDERS: &str = "shell:::{3936E9E4-D92C-4EEE-A85A-BC16D5EA0819}";
    const PKEY_HOME_IS_PINNED: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x30c8eef4_a832_41e2_ab32_e3c3ca28fd29),
        pid: 4,
    };

    /// Names and paths of the folders Windows lists as frequent, without the ones pinned
    /// there and without folders that are gone. Slow enough to keep off the UI thread.
    pub fn frequent_folders() -> windows::core::Result<Vec<(String, String)>> {
        let _com = ComScope::enter();
        let mut out = Vec::new();
        unsafe {
            let list = to_wide(FREQUENT_FOLDERS);
            let folder: IShellItem = SHCreateItemFromParsingName(PCWSTR(list.as_ptr()), None)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            loop {
                let mut next: [Option<IShellItem>; 1] = [None];
                let mut fetched = 0u32;
                if items.Next(&mut next, Some(&mut fetched)).is_err() || fetched == 0 {
                    break;
                }
                let Some(item) = next[0].take() else {
                    break;
                };
                let pinned = item
                    .cast::<IShellItem2>()
                    .and_then(|i| i.GetBool(&PKEY_HOME_IS_PINNED))
                    .is_ok_and(|b| b.as_bool());
                if pinned {
                    continue;
                }
                let (Ok(name), Ok(path)) = (
                    item.GetDisplayName(SIGDN_NORMALDISPLAY).map(|s| take_pwstr(s)),
                    item.GetDisplayName(SIGDN_FILESYSPATH).map(|s| take_pwstr(s)),
                ) else {
                    continue;
                };
                if Path::new(&maybe_extended_path(&path)).is_dir() {
                    out.push((name, path));
                }
            }
        }
        Ok(out)
    }

    /// Loads the list in the background and posts `WM_EXPLORER_FREQUENT_READY`. If that
    /// fails nothing is posted, so the previous list stays.
    pub fn spawn_frequent_load(hwnd: HWND) {
        static LOADING: AtomicBool = AtomicBool::new(false);
        if LOADING.swap(true, Ordering::AcqRel) {
            return;
        }
        let hwnd_raw = hwnd.0 as isize;
        std::thread::spawn(move || {
            let folders = frequent_folders();
            LOADING.store(false, Ordering::Release);
            let Ok(folders) = folders else {
                return;
            };
            let ptr = Box::into_raw(Box::new(folders));
            unsafe {
                let hwnd = HWND(hwnd_raw as *mut _);
                let sent =
                    PostMessageW(hwnd, WM_EXPLORER_FREQUENT_READY, WPARAM(0), LPARAM(ptr as isize));
                if sent.is_err() {
                    drop(Box::from_raw(ptr));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(paths: &[&str]) -> Vec<(String, String)> {
        paths.iter().map(|p| ("name".to_string(), p.to_string())).collect()
    }

    #[test]
    fn pinned_and_repeated_folders_are_left_out_and_order_is_kept() {
        let pinned = dirs(&[r"C:\Work"]);
        let frequent = dirs(&[r"D:\Zoo", r"c:\work\", r"D:\Art", r"d:\zoo"]);
        assert_eq!(unpinned_frequent(&pinned, &frequent), dirs(&[r"D:\Zoo", r"D:\Art"]));
    }
}
