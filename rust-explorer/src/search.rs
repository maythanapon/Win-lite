//! Finds files by name in the folders below the open one, in the background.

use crate::fs_win::file_entry;
use rust_explorer::cloud::in_cloud_folder;
use rust_explorer::model::FileEntry;
use rust_explorer::nav::{local_utc_offset_secs, maybe_extended_path};
use std::collections::VecDeque;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// `lparam` owns a `Box<SearchBatch>`.
pub const WM_EXPLORER_SEARCH: u32 = WM_APP + 19;

pub const MAX_FOUND: usize = 10_000;
/// Wait this long for the next key before reading any folder.
const TYPING_PAUSE: Duration = Duration::from_millis(200);
const BATCH_EVERY: Duration = Duration::from_millis(250);

pub struct SearchBatch {
    /// The search these belong to; compare with what `spawn_search` returned.
    pub run: Weak<()>,
    pub found: Vec<FileEntry>,
    pub done: bool,
    /// There were more than `MAX_FOUND`.
    pub limited: bool,
}

/// Searches below `dir` for names containing `text` (lowercase) and posts `WM_EXPLORER_SEARCH`.
/// Dropping the returned value stops the search.
pub fn spawn_search(hwnd: HWND, dir: String, text: String, show_hidden: bool) -> Arc<()> {
    let run = Arc::new(());
    let alive = Arc::downgrade(&run);
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        std::thread::sleep(TYPING_PAUSE);
        let stopped = || alive.strong_count() == 0;
        let post = |found, done, limited| {
            let batch = SearchBatch { run: alive.clone(), found, done, limited };
            let ptr = Box::into_raw(Box::new(batch));
            unsafe {
                let hwnd = HWND(hwnd_raw as *mut _);
                if PostMessageW(hwnd, WM_EXPLORER_SEARCH, WPARAM(0), LPARAM(ptr as isize)).is_err() {
                    drop(Box::from_raw(ptr));
                }
            }
        };
        let limited = find_below(&dir, &text, show_hidden, MAX_FOUND, &stopped, |found| {
            post(found, false, false)
        });
        if !stopped() {
            post(Vec::new(), true, limited);
        }
    });
    run
}

/// Folders still to read, as paths relative to the start, and how many are being read now.
struct Todo {
    folders: Mutex<(VecDeque<String>, usize)>,
    changed: Condvar,
}

impl Todo {
    fn next(&self, stopped: &dyn Fn() -> bool) -> Option<String> {
        let mut state = self.folders.lock().unwrap();
        loop {
            if stopped() {
                return None;
            }
            if let Some(folder) = state.0.pop_front() {
                state.1 += 1;
                return Some(folder);
            }
            if state.1 == 0 {
                return None;
            }
            state = self.changed.wait(state).unwrap();
        }
    }

    fn finish(&self, below: Vec<String>) {
        let mut state = self.folders.lock().unwrap();
        state.0.extend(below);
        state.1 -= 1;
        self.changed.notify_all();
    }
}

/// Hands over what it finds a few times a second, nearest folders first. Leaves out `dir`'s own
/// files, and does not follow links, which could lead back up. Returns whether it gave up at
/// `limit`.
fn find_below(
    dir: &str,
    text: &str,
    show_hidden: bool,
    limit: usize,
    stopped: &(dyn Fn() -> bool + Sync),
    mut deliver: impl FnMut(Vec<FileEntry>),
) -> bool {
    let root = PathBuf::from(maybe_extended_path(dir));
    let todo = Todo {
        folders: Mutex::new((VecDeque::from([String::new()]), 0)),
        changed: Condvar::new(),
    };
    let full = AtomicBool::new(false);
    let stop = || full.load(Ordering::Relaxed) || stopped();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 8));
    let (tx, rx) = channel();

    std::thread::scope(|scope| {
        for _ in 0..threads {
            let tx = tx.clone();
            let (root, todo, stop) = (&root, &todo, &stop);
            scope.spawn(move || {
                while let Some(folder) = todo.next(stop) {
                    let below = read_folder(root, &folder, text, show_hidden, stop, &tx);
                    todo.finish(below);
                }
            });
        }
        drop(tx);

        let (mut total, mut waiting, mut sent) = (0, Vec::new(), Instant::now());
        loop {
            match rx.recv_timeout(BATCH_EVERY) {
                Ok(found) => {
                    let room = limit - total;
                    if found.len() > room {
                        full.store(true, Ordering::Relaxed);
                    }
                    total += found.len().min(room);
                    waiting.extend(found.into_iter().take(room));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if !waiting.is_empty() && sent.elapsed() >= BATCH_EVERY {
                deliver(std::mem::take(&mut waiting));
                sent = Instant::now();
            }
        }
        if !waiting.is_empty() {
            deliver(waiting);
        }
    });
    full.into_inner()
}

/// Sends the matches in one folder and returns the folders in it. Skips what it may not read.
fn read_folder(
    root: &Path,
    folder: &str,
    text: &str,
    show_hidden: bool,
    stopped: &dyn Fn() -> bool,
    tx: &Sender<Vec<FileEntry>>,
) -> Vec<String> {
    let path = if folder.is_empty() { root.to_path_buf() } else { root.join(folder) };
    let mut below = Vec::new();
    let mut found = Vec::new();
    let mut in_cloud = None;
    for item in fs::read_dir(&path).into_iter().flatten().flatten() {
        if stopped() {
            break;
        }
        let name = item.file_name().to_string_lossy().to_string();
        let Ok(meta) = item.metadata() else {
            continue;
        };
        let hidden = name.starts_with('.') || meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0;
        if hidden && !show_hidden {
            continue;
        }
        if !folder.is_empty() && name.to_lowercase().contains(text) {
            let in_cloud = *in_cloud.get_or_insert_with(|| in_cloud_folder(&path.to_string_lossy()));
            if let Some(mut entry) = file_entry(&item, show_hidden, local_utc_offset_secs(), in_cloud) {
                entry.found_in = Some(folder.to_string());
                found.push(entry);
            }
        }
        if meta.is_dir() {
            below.push(if folder.is_empty() { name } else { format!("{folder}\\{name}") });
        }
    }
    if !found.is_empty() {
        let _ = tx.send(found);
    }
    below
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("my-explorer-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn add(&self, file: &str) {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }

        fn find(&self, text: &str, show_hidden: bool, limit: usize) -> (Vec<String>, bool) {
            let mut found = Vec::new();
            let dir = self.0.to_string_lossy();
            let limited = find_below(&dir, text, show_hidden, limit, &|| false, |batch| {
                found.extend(batch.into_iter().map(|e| {
                    assert!(Path::new(&e.path).exists());
                    format!("{}|{}", e.found_in.unwrap(), e.name)
                }))
            });
            found.sort();
            (found, limited)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn finds_files_and_folders_at_any_depth_but_not_in_the_open_folder() {
        let dir = TestDir::new("depth");
        for file in ["report.txt", "a/Report 1.txt", "a/b/c/old-REPORT.pdf", "a/other.txt", "x/reports/y.txt"] {
            dir.add(file);
        }
        let expected = [r"a\b\c|old-REPORT.pdf", "a|Report 1.txt", "x|reports"].map(String::from);
        assert_eq!(dir.find("report", false, 100), (expected.to_vec(), false));
    }

    #[test]
    fn hidden_folders_are_searched_only_when_shown() {
        let dir = TestDir::new("hidden");
        dir.add("a/.git/config.txt");
        assert_eq!(dir.find("config", false, 100).0, Vec::<String>::new());
        assert_eq!(dir.find("config", true, 100).0, [r"a\.git|config.txt"]);
    }

    #[test]
    fn a_link_back_to_the_start_does_not_loop() {
        let dir = TestDir::new("link");
        dir.add("a/file.txt");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(dir.0.join("a").join("back"))
            .arg(&dir.0)
            .output()
            .unwrap();
        assert!(made.status.success());
        assert_eq!(dir.find("file", false, 100).0, ["a|file.txt"]);
        fs::remove_dir(dir.0.join("a").join("back")).unwrap();
    }

    #[test]
    fn stops_at_the_limit_and_when_told_to() {
        let dir = TestDir::new("limit");
        for i in 0..20 {
            dir.add(&format!("d{i}/file.txt"));
        }
        let (found, limited) = dir.find("file", false, 5);
        assert_eq!((found.len(), limited), (5, true));
        assert!(!dir.find("file", false, 20).1);

        let checks = std::sync::atomic::AtomicUsize::new(0);
        for i in 0..1000 {
            dir.add(&format!("many/file{i}.txt"));
        }
        let mut found = 0;
        let stopped = || checks.fetch_add(1, Ordering::Relaxed) > 200;
        find_below(&dir.0.to_string_lossy(), "file", false, 5000, &stopped, |b| found += b.len());
        assert!(found < 300, "kept reading a folder after the stop: {found}");

        let mut batches = 0;
        find_below(&dir.0.to_string_lossy(), "file", false, 100, &|| true, |_| batches += 1);
        assert_eq!(batches, 0);
    }
}
