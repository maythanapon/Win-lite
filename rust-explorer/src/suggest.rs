//! Folders offered while a path is typed in the address bar.

use crate::nav::natural_cmp;

const MOST_SHOWN: usize = 10;

#[derive(Debug, Clone, Default)]
pub struct Suggestions {
    /// What the address bar holds, once it is being edited.
    text: Option<String>,
    /// What was typed before one of `shown` was picked.
    typed: String,
    folder: String,
    names: Vec<String>,
    shown: Vec<String>,
    picked: Option<usize>,
}

/// Splits `C:\\Users\\Pub` into the folder `C:\\Users\\` and the unfinished name `Pub`.
fn split(typed: &str) -> Option<(String, String)> {
    let path = typed.replace('/', "\\");
    let end = path.rfind('\\')? + 1;
    let is_full = path.as_bytes().get(1) == Some(&b':') || path.starts_with("\\\\") && end > 2;
    is_full.then(|| (path[..end].to_string(), path[end..].to_string()))
}

impl Suggestions {
    /// Follows the text of the address bar, `None` when it is not being edited. Returns a folder
    /// if its subfolders are needed: pass them to `loaded`.
    pub fn follow(&mut self, text: Option<&str>) -> Option<String> {
        let Some(text) = text else {
            *self = Self::default();
            return None;
        };
        // Nothing is offered until something is typed.
        let is_first = self.text.is_none();
        if is_first || self.text.as_deref() == Some(text) {
            self.text = Some(text.to_string());
            return None;
        }
        self.text = Some(text.to_string());
        self.typed = text.to_string();
        let folder = split(text).map(|(folder, _)| folder).unwrap_or_default();
        let is_new = !folder.eq_ignore_ascii_case(&self.folder);
        if is_new {
            self.folder = folder;
            self.names.clear();
        }
        self.update();
        (is_new && !self.folder.is_empty()).then(|| self.folder.clone())
    }

    pub fn loaded(&mut self, folder: &str, mut names: Vec<String>) {
        if self.folder != folder {
            return;
        }
        names.sort_by(|a, b| natural_cmp(a, b));
        self.names = names;
        if self.picked.is_none() {
            self.update();
        }
    }

    fn update(&mut self) {
        self.picked = None;
        self.shown.clear();
        let Some((folder, start)) = split(&self.typed) else {
            return;
        };
        let start = start.to_lowercase();
        let matching = self.names.iter().filter(|name| name.to_lowercase().starts_with(&start));
        self.shown = matching.take(MOST_SHOWN).map(|name| format!("{folder}{name}")).collect();
    }

    /// Picks the next or previous one and returns the new text for the address bar. After the
    /// last one comes what was typed.
    pub fn step(&mut self, down: bool) -> Option<String> {
        let last = self.shown.len().checked_sub(1)?;
        self.picked = match (self.picked, down) {
            (None, true) => Some(0),
            (None, false) => Some(last),
            (Some(i), true) => (i < last).then_some(i + 1),
            (Some(i), false) => i.checked_sub(1),
        };
        let text = self.picked.map_or(&self.typed, |i| &self.shown[i]).clone();
        self.text = Some(text.clone());
        Some(text)
    }

    /// The picked folder, or else the first one, ready for typing the next part.
    pub fn complete(&self) -> Option<String> {
        self.shown.get(self.picked.unwrap_or(0)).map(|path| format!("{path}\\"))
    }

    pub fn shown(&self) -> &[String] {
        &self.shown
    }

    pub fn picked(&self) -> Option<usize> {
        self.picked
    }
}

#[cfg(windows)]
pub mod win {
    use crate::nav::maybe_extended_path;
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

    /// `lparam` is a `Box<SubfolderNames>`.
    pub const WM_EXPLORER_SUBFOLDERS: u32 = WM_APP + 21;
    const HIDDEN: u32 = 0x2;

    pub struct SubfolderNames {
        pub folder: String,
        pub names: Vec<String>,
    }

    fn subfolder_names(folder: &str, show_hidden: bool) -> Vec<String> {
        let Ok(items) = std::fs::read_dir(maybe_extended_path(folder)) else {
            return Vec::new();
        };
        let is_offered = |item: &std::fs::DirEntry| {
            item.metadata().is_ok_and(|m| {
                let is_folder = m.is_dir() || m.is_symlink() && item.path().is_dir();
                is_folder && (show_hidden || m.file_attributes() & HIDDEN == 0)
            })
        };
        let names = items.flatten().filter(is_offered);
        names.map(|item| item.file_name().to_string_lossy().into_owned()).collect()
    }

    /// Reads the names in the background, because a network folder may take long.
    pub fn spawn_subfolder_names(hwnd: HWND, folder: String, show_hidden: bool) {
        let hwnd = hwnd.0 as isize;
        std::thread::spawn(move || {
            let names = subfolder_names(&folder, show_hidden);
            let ptr = Box::into_raw(Box::new(SubfolderNames { folder, names }));
            unsafe {
                let (hwnd, lparam) = (HWND(hwnd as *mut _), LPARAM(ptr as isize));
                if PostMessageW(hwnd, WM_EXPLORER_SUBFOLDERS, WPARAM(0), lparam).is_err() {
                    drop(Box::from_raw(ptr));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typing(text: &str) -> Suggestions {
        let mut s = Suggestions::default();
        assert_eq!(s.follow(Some("D:\\Old")), None);
        assert_eq!(s.follow(Some(text)), Some("C:\\".to_string()));
        s.loaded("C:\\", ["Users", "Program Files", "Pub 10", "Pub 2"].map(String::from).to_vec());
        s
    }

    #[test]
    fn folders_that_start_with_the_typed_text_are_offered() {
        let mut s = typing("C:\\p");
        assert_eq!(s.shown(), ["C:\\Program Files", "C:\\Pub 2", "C:\\Pub 10"]);
        assert_eq!(s.follow(Some("c:/PUB")), None);
        assert_eq!(s.shown(), ["c:\\Pub 2", "c:\\Pub 10"]);
        assert_eq!(s.follow(None), None);
        assert!(s.shown().is_empty());
    }

    #[test]
    fn arrows_fill_in_the_path_and_come_back_to_what_was_typed() {
        let mut s = typing("C:\\pub");
        assert_eq!(s.step(true).as_deref(), Some("C:\\Pub 2"));
        assert_eq!(s.follow(Some("C:\\Pub 2")), None);
        assert_eq!((s.shown().len(), s.picked()), (2, Some(0)));
        assert_eq!(s.complete().as_deref(), Some("C:\\Pub 2\\"));
        assert_eq!(s.step(false).as_deref(), Some("C:\\pub"));
        assert_eq!(s.step(false).as_deref(), Some("C:\\Pub 10"));
    }

    #[test]
    fn only_full_paths_are_looked_up() {
        assert_eq!(split("Pictures\\a"), None);
        assert_eq!(split("C:"), None);
        assert_eq!(split("\\\\server"), None);
        assert_eq!(split("\\\\server\\share\\a").unwrap().1, "a");
    }

    #[test]
    fn a_list_that_comes_late_is_ignored() {
        let mut s = typing("C:\\u");
        assert_eq!(s.follow(Some("D:\\u")), Some("D:\\".to_string()));
        s.loaded("C:\\", vec!["Users".to_string()]);
        assert!(s.shown().is_empty());
    }
}
