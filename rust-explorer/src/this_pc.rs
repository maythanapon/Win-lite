//! What the This PC page shows besides the drives: the newest downloads, and how cards line up.

use std::fs::Metadata;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub name: String,
    pub path: String,
    pub size: u64,
    /// When the file appeared, in UTC seconds.
    pub added_secs: i64,
}

/// Browsers write to these until the download is done.
const UNFINISHED: [&str; 6] = ["crdownload", "part", "partial", "download", "opdownload", "tmp"];

/// The newest finished files directly in `dir`, newest first. Sorts by when a file appeared:
/// a download can keep the date it was last changed on the server.
pub fn newest_downloads(dir: &Path, limit: usize) -> std::io::Result<Vec<Download>> {
    let mut files: Vec<Download> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|item| {
            let meta = item.metadata().ok()?;
            let name = item.file_name().to_string_lossy().to_string();
            let unfinished = Path::new(&name)
                .extension()
                .is_some_and(|e| UNFINISHED.iter().any(|u| e.eq_ignore_ascii_case(u)));
            if !meta.is_file() || is_hidden(&name, &meta) || unfinished {
                return None;
            }
            Some(Download {
                name,
                path: item.path().to_string_lossy().to_string(),
                size: meta.len(),
                added_secs: unix_secs(meta.created().or_else(|_| meta.modified()).ok()?),
            })
        })
        .collect();
    files.sort_by(|a, b| b.added_secs.cmp(&a.added_secs).then_with(|| a.name.cmp(&b.name)));
    files.truncate(limit);
    Ok(files)
}

fn unix_secs(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(windows)]
fn is_hidden(name: &str, meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 2;
    name.starts_with('.') || meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(name: &str, _: &Metadata) -> bool {
    name.starts_with('.')
}

/// Cards of one size, placed left to right in rows.
#[derive(Debug, Clone, Copy)]
pub struct CardGrid {
    pub card_w: f32,
    pub card_h: f32,
    pub gap: f32,
    per_row: usize,
}

impl CardGrid {
    pub fn new(available_w: f32, card_w: f32, card_h: f32, gap: f32) -> Self {
        let per_row = ((available_w + gap) / (card_w + gap)).floor().max(1.0) as usize;
        Self { card_w, card_h, gap, per_row }
    }

    /// Top left corner of card `i`, relative to the grid.
    pub fn offset(&self, i: usize) -> (f32, f32) {
        (
            (i % self.per_row) as f32 * (self.card_w + self.gap),
            (i / self.per_row) as f32 * (self.card_h + self.gap),
        )
    }

    pub fn height(&self, count: usize) -> f32 {
        let rows = count.div_ceil(self.per_row) as f32;
        (rows * (self.card_h + self.gap) - self.gap).max(0.0)
    }
}

#[cfg(windows)]
pub mod win {
    use super::newest_downloads;
    use crate::undo::win::take_pwstr;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

    /// `lparam` owns a `Box<Vec<Download>>`.
    pub const WM_EXPLORER_DOWNLOADS_READY: u32 = WM_APP + 18;
    const SHOWN: usize = 10;

    /// Reads the Downloads folder in the background and posts `WM_EXPLORER_DOWNLOADS_READY`.
    /// If that fails nothing is posted, so the previous list stays.
    pub fn spawn_downloads_load(hwnd: HWND) {
        static LOADING: AtomicBool = AtomicBool::new(false);
        if LOADING.swap(true, Ordering::AcqRel) {
            return;
        }
        let hwnd_raw = hwnd.0 as isize;
        std::thread::spawn(move || {
            let files = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }
                .ok()
                .and_then(|dir| newest_downloads(Path::new(&unsafe { take_pwstr(dir) }), SHOWN).ok());
            LOADING.store(false, Ordering::Release);
            let Some(files) = files else {
                return;
            };
            let ptr = Box::into_raw(Box::new(files));
            unsafe {
                let hwnd = HWND(hwnd_raw as *mut _);
                let sent =
                    PostMessageW(hwnd, WM_EXPLORER_DOWNLOADS_READY, WPARAM(0), LPARAM(ptr as isize));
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

    #[cfg(windows)]
    #[test]
    fn newest_finished_files_come_first_by_the_time_they_appeared() {
        use std::fs::{File, FileTimes};
        use std::os::windows::fs::FileTimesExt;
        use std::time::Duration;

        let dir = std::env::temp_dir().join(format!("my-explorer-downloads-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        let add = |name: &str, created: u64, modified: u64| {
            let at = |s| UNIX_EPOCH + Duration::from_secs(1_700_000_000 + s);
            let times = FileTimes::new().set_created(at(created)).set_modified(at(modified));
            File::create(dir.join(name)).unwrap().set_times(times).unwrap();
        };
        add("old.zip", 10, 90);
        add("new.pdf", 30, 1);
        add("middle.txt", 20, 50);
        add("busy.zip.crdownload", 40, 40);
        add("BUSY.PART", 40, 40);
        add(".hidden", 40, 40);

        let names = |limit| {
            let files = newest_downloads(&dir, limit).unwrap();
            files.into_iter().map(|f| f.name).collect::<Vec<_>>()
        };
        let (all, two) = (names(10), names(2));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(all, ["new.pdf", "middle.txt", "old.zip"]);
        assert_eq!(two, ["new.pdf", "middle.txt"]);
    }

    #[test]
    fn cards_wrap_to_the_next_row_and_never_disappear() {
        let grid = CardGrid::new(210.0, 100.0, 50.0, 10.0);
        assert_eq!(grid.offset(1), (110.0, 0.0));
        assert_eq!(grid.offset(2), (0.0, 60.0));
        assert_eq!((grid.height(0), grid.height(2), grid.height(3)), (0.0, 50.0, 110.0));
        let narrow = CardGrid::new(40.0, 100.0, 50.0, 10.0);
        assert_eq!(narrow.offset(1), (0.0, 60.0));
    }
}
