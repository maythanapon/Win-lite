//! Reads when photos were taken, in the background.
//!
//! A folder with thousands of photos takes a while: rows on screen go first, and the rest is only
//! read to sort by it. Photos that are not on this device
//! are skipped, because reading them would download them.

use crate::cloud::CloudState;
use crate::model::FileEntry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

struct Known {
    modified_secs: i64,
    size: u64,
    taken: Option<i64>,
}

pub struct Job {
    pub path: String,
    modified_secs: i64,
    size: u64,
}

#[derive(Default)]
struct TakenStore {
    known: HashMap<String, Known>,
    on_screen: VecDeque<Job>,
    rest: VecDeque<Job>,
    loading: HashSet<String>,
    last_report: Option<Instant>,
    /// Where dates are saved. Loaded when a folder first needs them.
    file: Option<PathBuf>,
    loaded: bool,
    unsaved: bool,
    last_save: Option<Instant>,
}

/// Whether `entry` can have a date taken that may be read now.
fn is_readable_photo(entry: &FileEntry) -> bool {
    !entry.is_dir
        && !matches!(entry.cloud, Some(CloudState::OnlineOnly | CloudState::Waiting))
        && matches!(
            entry.extension.as_str(),
            "jpg" | "jpeg" | "heic" | "heif" | "tif" | "tiff" | "png" | "webp" | "dng" | "cr2"
                | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2"
        )
}

/// The job for `entry`, if it is a photo that can be read.
pub fn job(entry: &FileEntry) -> Option<Job> {
    is_readable_photo(entry).then(|| Job {
        path: entry.path.clone(),
        modified_secs: entry.modified_secs,
        size: entry.size,
    })
}

impl TakenStore {
    /// `None` if it has not been read since the file last changed.
    fn get(&self, path: &str, modified_secs: i64, size: u64) -> Option<Option<i64>> {
        let known = self.known.get(path)?;
        (known.modified_secs == modified_secs && known.size == size).then_some(known.taken)
    }

    fn is_wanted(&self, job: &Job) -> bool {
        !self.loading.contains(&job.path)
            && self.get(&job.path, job.modified_secs, job.size).is_none()
    }

    /// Reads these when nothing on screen is left to read.
    fn queue(&mut self, jobs: impl Iterator<Item = Job>) {
        let queued: HashSet<&str> = self.rest.iter().map(|j| j.path.as_str()).collect();
        let jobs: Vec<Job> =
            jobs.filter(|j| self.is_wanted(j) && !queued.contains(j.path.as_str())).collect();
        self.rest.extend(jobs);
    }

    /// Removes jobs from the front that have been done meanwhile.
    fn skip_done(&mut self) {
        while self.on_screen.front().is_some_and(|j| !self.is_wanted(j)) {
            self.on_screen.pop_front();
        }
        while self.rest.front().is_some_and(|j| !self.is_wanted(j)) {
            self.rest.pop_front();
        }
    }

    fn next(&mut self) -> Option<Job> {
        self.skip_done();
        let job = self.on_screen.pop_front().or_else(|| self.rest.pop_front())?;
        self.loading.insert(job.path.clone());
        Some(job)
    }

    fn finish(&mut self, job: Job, taken: Option<i64>) {
        self.loading.remove(&job.path);
        let known = Known { modified_secs: job.modified_secs, size: job.size, taken };
        self.known.insert(job.path, known);
        self.unsaved = true;
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        for (path, k) in &self.known {
            let taken = k.taken.map(|t| t.to_string()).unwrap_or_default();
            text.push_str(&format!("{}\t{}\t{taken}\t{path}\n", k.modified_secs, k.size));
        }
        text
    }

    /// Adds saved dates. Skips lines it cannot read.
    fn load_text(&mut self, text: &str) {
        for line in text.lines() {
            let mut parts = line.splitn(4, '\t');
            let mut next = || parts.next();
            let (Some(modified), Some(size), Some(taken), Some(path)) =
                (next(), next(), next(), next())
            else {
                continue;
            };
            let (Ok(modified_secs), Ok(size)) = (modified.parse(), size.parse()) else {
                continue;
            };
            let known = Known { modified_secs, size, taken: taken.parse().ok() };
            self.known.entry(path.to_string()).or_insert(known);
        }
    }

    fn is_idle(&mut self) -> bool {
        self.skip_done();
        self.on_screen.is_empty() && self.rest.is_empty() && self.loading.is_empty()
    }
}

static STORE: Mutex<Option<TakenStore>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();

fn with_store<T>(f: impl FnOnce(&mut TakenStore) -> T) -> T {
    f(STORE.lock().unwrap().get_or_insert_with(TakenStore::default))
}

/// Writes the dates read so far into `entries`. With `read_all`, reads the others too.
pub fn fill(entries: &mut Arc<Vec<FileEntry>>, read_all: bool) {
    let has_jobs = with_store(|store| {
        if let (false, Some(file)) = (store.loaded, &store.file) {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            store.loaded = true;
            store.load_text(&text);
        }
        let new: Vec<(usize, Option<i64>)> = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let taken = store.get(&e.path, e.modified_secs, e.size)?;
                (taken != e.taken).then_some((i, taken))
            })
            .collect();
        if !new.is_empty() {
            let entries = Arc::make_mut(entries);
            for (i, taken) in new {
                entries[i].taken = taken;
            }
        }
        if read_all {
            store.queue(entries.iter().filter_map(job));
        }
        !store.rest.is_empty()
    });
    if has_jobs {
        WAKE.notify_all();
    }
}

/// Reads these next, and no longer those that were on screen before.
pub fn show(jobs: Vec<Job>) {
    let has_jobs = with_store(|store| {
        store.on_screen = jobs.into_iter().filter(|j| store.is_wanted(j)).collect();
        !store.on_screen.is_empty()
    });
    if has_jobs {
        WAKE.notify_all();
    }
}

/// Stops reading what `fill` asked for. Fill the folders that still need it again.
pub fn forget_rest() {
    with_store(|store| store.rest.clear());
}

/// How many photos `fill` still has to read.
pub fn left() -> usize {
    with_store(|store| store.rest.len())
}

#[cfg(windows)]
pub mod win {
    use super::{with_store, STORE, WAKE};
    use crate::cloud::{cloud_state, CloudState};
    use crate::exif;
    use crate::nav::{local_utc_offset_secs, maybe_extended_path};
    use std::fs::File;
    use std::os::windows::fs::MetadataExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};
    use windows::core::{GUID, HSTRING};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
    use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

    /// More dates can be filled in.
    pub const WM_EXPLORER_TAKEN_READY: u32 = WM_APP + 20;

    const WORKERS: usize = 4;
    /// Sorting a big folder again takes a moment, so results come in groups.
    const REPORT_EVERY: Duration = Duration::from_millis(1000);
    /// So that closing the app does not lose minutes of reading.
    const SAVE_EVERY: Duration = Duration::from_secs(15);
    const PKEY_PHOTO_DATE_TAKEN: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x14b81da1_0135_4d31_96d9_6cbfc9671a99),
        pid: 36867,
    };

    /// When the photo was taken, in seconds since 1970 on the camera's clock. Dates are saved, so
    /// they must not depend on this computer's time zone. Windows' reader is slow, so it is
    /// only asked when ours finds nothing.
    pub fn date_taken(path: &str) -> Option<i64> {
        let own = File::open(maybe_extended_path(path))
            .ok()
            .and_then(|mut file| exif::date_taken(&mut file))
            .and_then(|text| exif::date_to_secs(&text));
        own.or_else(|| Some(windows_date_taken(path)? + local_utc_offset_secs()))
    }

    /// In UTC.
    fn windows_date_taken(path: &str) -> Option<i64> {
        let time = unsafe {
            let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
            item.GetFileTime(&PKEY_PHOTO_DATE_TAKEN).ok()?
        };
        let ticks = (i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime);
        Some(ticks / 10_000_000 - 11_644_473_600)
    }

    /// Whether reading the file would download it. It may have left this device since it was
    /// listed.
    fn would_download(path: &str) -> bool {
        std::fs::metadata(maybe_extended_path(path)).is_ok_and(|m| {
            let state = cloud_state(m.file_attributes(), false);
            matches!(state, Some(CloudState::OnlineOnly | CloudState::Waiting))
        })
    }

    /// Starts the threads that read. They wait until there is something to do.
    pub fn start(hwnd: HWND) {
        let hwnd_raw = hwnd.0 as isize;
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        with_store(|store| {
            store.file = base.map(|b| b.join("MyExplorer").join("dates_taken.txt"));
        });
        for _ in 0..WORKERS {
            std::thread::spawn(move || work(hwnd_raw));
        }
    }

    fn work(hwnd_raw: isize) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        loop {
            let job = {
                let mut guard = STORE.lock().unwrap();
                loop {
                    if let Some(job) = guard.as_mut().and_then(|store| store.next()) {
                        break job;
                    }
                    guard = WAKE.wait(guard).unwrap();
                }
            };
            let read = (!would_download(&job.path)).then(|| date_taken(&job.path));
            let (report, save) = with_store(|store| {
                match read {
                    Some(taken) => store.finish(job, taken),
                    None => _ = store.loading.remove(&job.path),
                }
                let idle = store.is_idle();
                let due = store.unsaved
                    && (idle || store.last_report.map_or(true, |t| t.elapsed() >= REPORT_EVERY));
                if due {
                    store.last_report = Some(Instant::now());
                }
                let last_save = *store.last_save.get_or_insert_with(Instant::now);
                let save = (idle || last_save.elapsed() >= SAVE_EVERY)
                    && std::mem::take(&mut store.unsaved);
                if save {
                    store.last_save = Some(Instant::now());
                }
                (due, save.then(|| (store.file.clone(), store.to_text())))
            });
            if report {
                unsafe {
                    let hwnd = HWND(hwnd_raw as *mut _);
                    let _ = PostMessageW(hwnd, WM_EXPLORER_TAKEN_READY, WPARAM(0), LPARAM(0));
                }
            }
            if let Some((Some(file), text)) = save {
                let new = file.with_extension(format!("{}.tmp", std::process::id()));
                if std::fs::write(&new, text).is_ok() && std::fs::rename(&new, &file).is_err() {
                    let _ = std::fs::remove_file(&new);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(path: &str) -> Job {
        Job { path: path.to_string(), modified_secs: 1, size: 2 }
    }

    #[test]
    fn rows_on_screen_are_read_first_and_nothing_twice() {
        let mut store = TakenStore::default();
        store.rest = ["a", "b", "c"].map(photo).into();
        store.on_screen = ["c", "a"].map(photo).into();
        let order: Vec<String> = std::iter::from_fn(|| store.next().map(|j| j.path)).collect();
        assert_eq!(order, ["c", "a", "b"]);
    }

    #[test]
    fn dates_are_saved_and_loaded() {
        let mut store = TakenStore::default();
        store.finish(photo(r"C:\p\a, b.jpg"), Some(5));
        store.finish(photo(r"C:\p\c.jpg"), None);
        let text = store.to_text();

        let mut loaded = TakenStore::default();
        loaded.finish(photo(r"C:\p\c.jpg"), Some(7));
        loaded.load_text(&format!("broken\n1\tx\t\tC:\\bad\n{text}"));
        assert_eq!(loaded.get(r"C:\p\a, b.jpg", 1, 2), Some(Some(5)));
        // What was read since is newer than the file.
        assert_eq!(loaded.get(r"C:\p\c.jpg", 1, 2), Some(Some(7)));
        assert_eq!(loaded.known.len(), 2);
    }

    #[test]
    fn asking_twice_does_not_queue_twice() {
        let mut store = TakenStore::default();
        store.queue(["a", "b"].map(photo).into_iter());
        store.queue(["b", "c"].map(photo).into_iter());
        assert_eq!(store.rest.len(), 3);
    }

    #[test]
    fn a_date_is_kept_until_the_file_changes() {
        let mut store = TakenStore::default();
        store.finish(photo("a"), Some(5));
        store.finish(photo("b"), None);
        assert_eq!(store.get("a", 1, 2), Some(Some(5)));
        assert_eq!(store.get("b", 1, 2), Some(None));
        assert_eq!(store.get("a", 9, 2), None);

        // Only known photos are left, so there is nothing to wait for.
        store.rest = ["a", "b"].map(photo).into();
        assert!(store.is_idle());
    }
}
