//! Runs copy, move, delete, undo and redo on real files.
//!
//! Every test works in its own folder under `target/tmp`. Tests that use the
//! Recycle Bin remove what they put there and touch nothing else in it.
#![cfg(windows)]

use rust_explorer::transfer::{drop_files, paste_files, TransferReport};
use rust_explorer::undo::win::{
    com_delete_paths, com_rename_item, enumerate_recycle_bin_entries, execute_redo, execute_undo, Conflict,
};
use rust_explorer::undo::UndoRecord;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use windows::Win32::Foundation::HWND;

/// The Recycle Bin is shared, so tests that use it take turns.
static BIN: Mutex<()> = Mutex::new(());

struct Sandbox {
    root: PathBuf,
    bin: Option<MutexGuard<'static, ()>>,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("file_ops_{name}"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        Self { root, bin: None }
    }

    fn with_recycle_bin(name: &str) -> Self {
        let turn = BIN.lock().unwrap_or_else(|e| e.into_inner());
        let mut sandbox = Self::new(name);
        sandbox.bin = Some(turn);
        sandbox
    }

    fn path(&self, rel: &str) -> String {
        self.root.join(rel).to_string_lossy().replace('/', "\\")
    }

    fn write(&self, rel: &str, text: &str) -> String {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        self.path(rel)
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    fn exists(&self, rel: &str) -> bool {
        self.root.join(rel).exists()
    }

    fn names(&self, rel: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.root.join(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }
}

impl Sandbox {
    fn clean_recycle_bin(&self) {
        let root = self.root.to_string_lossy().replace('/', "\\").to_lowercase();
        for entry in enumerate_recycle_bin_entries().unwrap_or_default() {
            let from = entry.type_label.to_lowercase();
            if from != root && !from.starts_with(&format!("{root}\\")) {
                continue;
            }
            // `$Rxxxxxx` holds the data and `$Ixxxxxx` the matching record.
            let data = PathBuf::from(&entry.path);
            let Some(name) = data.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(id) = name.strip_prefix("$R") else {
                continue;
            };
            let _ = fs::remove_file(data.with_file_name(format!("$I{id}")));
            let _ = fs::remove_dir_all(&data);
            let _ = fs::remove_file(&data);
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if self.bin.is_some() {
            self.clean_recycle_bin();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn no_window() -> HWND {
    HWND::default()
}

/// `Conflict::Ask` would open a window and wait, so tests answer "replace" up front.
fn paste(dest: &str, sources: &[String], is_move: bool) -> Result<TransferReport, String> {
    paste_files(no_window(), dest, sources, is_move, Conflict::Replace)
}

fn drop_on(dest: &str, sources: &[String], ctrl_held: bool) -> TransferReport {
    drop_files(no_window(), dest, sources, ctrl_held, false, Conflict::Replace).unwrap()
}

fn copy(dest: &str, sources: &[String]) -> (usize, Vec<UndoRecord>) {
    let report = paste(dest, sources, false).unwrap();
    (report.copied, report.undo)
}

fn cut(dest: &str, sources: &[String]) -> (usize, Vec<UndoRecord>) {
    let report = paste(dest, sources, true).unwrap();
    (report.moved, report.undo)
}

fn undo(records: &[UndoRecord]) {
    for record in records {
        execute_undo(no_window(), record).unwrap();
    }
}

fn redo(records: &[UndoRecord]) {
    for record in records {
        execute_redo(no_window(), record).unwrap();
    }
}

#[test]
fn copy_keeps_the_source_and_its_contents() {
    let s = Sandbox::new("copy");
    let a = s.write("src/a.txt", "one");
    let (n, _) = copy(&s.path("dst"), &[a]);
    assert_eq!(n, 1);
    assert_eq!(s.read("src/a.txt"), "one");
    assert_eq!(s.read("dst/a.txt"), "one");
}

#[test]
fn copy_handles_thai_names_and_nested_folders() {
    let s = Sandbox::new("copy_tree");
    s.write("src/งาน/ย่อย/รายงาน.txt", "สวัสดี");
    copy(&s.path("dst"), &[s.path("src/งาน")]);
    assert_eq!(s.read("dst/งาน/ย่อย/รายงาน.txt"), "สวัสดี");
}

#[test]
fn copy_replaces_a_file_with_the_same_name() {
    let s = Sandbox::new("copy_replace");
    let a = s.write("src/a.txt", "new");
    s.write("dst/a.txt", "old");
    copy(&s.path("dst"), &[a]);
    assert_eq!(s.names("dst"), ["a.txt"]);
    assert_eq!(s.read("dst/a.txt"), "new");
}

#[test]
fn copy_merges_a_folder_with_the_same_name() {
    let s = Sandbox::new("copy_merge");
    s.write("src/f/new.txt", "new");
    s.write("dst/f/old.txt", "old");
    copy(&s.path("dst"), &[s.path("src/f")]);
    assert_eq!(s.names("dst"), ["f"]);
    assert_eq!(s.names("dst/f"), ["new.txt", "old.txt"]);
}

#[test]
fn undoing_a_copy_never_removes_what_was_there_before() {
    let s = Sandbox::with_recycle_bin("undo_replace");
    let a = s.write("src/a.txt", "new");
    let b = s.write("src/b.txt", "b");
    s.write("src/f/new.txt", "new");
    s.write("dst/a.txt", "old");
    s.write("dst/f/old.txt", "old");
    let (_, records) = copy(&s.path("dst"), &[a, b, s.path("src/f")]);
    undo(&records);
    assert_eq!(s.names("dst"), ["a.txt", "f"]);
    assert_eq!(s.read("dst/f/old.txt"), "old");
}

#[test]
fn copy_into_the_same_folder_makes_a_copy() {
    let s = Sandbox::new("copy_same");
    let a = s.write("src/a.txt", "one");
    copy(&s.path("src"), std::slice::from_ref(&a));
    copy(&s.path("src"), &[a]);
    assert_eq!(s.names("src"), ["a - Copy (2).txt", "a - Copy.txt", "a.txt"]);
}

#[test]
fn two_sources_with_the_same_name_are_both_kept() {
    let s = Sandbox::new("same_name");
    let one = s.write("src/1/a.txt", "one");
    let two = s.write("src/2/a.txt", "two");
    copy(&s.path("dst"), &[one, two]);
    assert_eq!(s.read("dst/a.txt"), "one");
    assert_eq!(s.read("dst/a - Copy.txt"), "two");
}

#[test]
fn move_removes_the_source_and_can_be_undone_and_redone() {
    let s = Sandbox::new("move");
    let a = s.write("src/a.txt", "one");
    let (n, records) = cut(&s.path("dst"), &[a]);
    assert_eq!(n, 1);
    assert!(!s.exists("src/a.txt"));
    assert_eq!(s.read("dst/a.txt"), "one");
    undo(&records);
    assert_eq!(s.read("src/a.txt"), "one");
    assert!(!s.exists("dst/a.txt"));
    redo(&records);
    assert_eq!(s.read("dst/a.txt"), "one");
}

#[test]
fn move_into_the_same_folder_changes_nothing() {
    let s = Sandbox::new("move_same");
    let a = s.write("src/a.txt", "one");
    let (n, _) = cut(&s.path("src"), &[a]);
    assert_eq!(n, 0);
    assert_eq!(s.names("src"), ["a.txt"]);
}

#[test]
fn undoing_a_move_does_not_overwrite_a_newer_file() {
    let s = Sandbox::new("undo_move_taken");
    let a = s.write("src/a.txt", "moved");
    let (_, records) = cut(&s.path("dst"), &[a]);
    s.write("src/a.txt", "newer");
    let result = execute_undo(no_window(), &records[0]);
    assert_eq!(s.read("src/a.txt"), "newer");
    assert_eq!(s.read("dst/a.txt"), "moved");
    assert!(result.is_err());
}

#[test]
fn a_folder_is_not_pasted_into_itself() {
    let s = Sandbox::new("into_self");
    s.write("src/f/a.txt", "one");
    for is_move in [false, true] {
        let report = paste(&s.path("src/f"), &[s.path("src/f")], is_move).unwrap();
        assert!(report.problem.is_some());
    }
    assert_eq!(s.names("src/f"), ["a.txt"]);
}

#[test]
fn a_long_path_never_overwrites_silently() {
    let s = Sandbox::new("long");
    let deep = format!("dst/{}/{}", "d".repeat(100), "e".repeat(100));
    let name = "n".repeat(60);
    let a = s.write(&format!("src/{name}.txt"), "new");
    // Written through `\\?\`, because the full path is over the usual limit.
    let dir = PathBuf::from(format!(r"\\?\{}", s.path(&deep).replace('/', "\\")));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{name}.txt")), "old").unwrap();
    copy(&s.path(&deep), &[a]);
    let kept = fs::read_to_string(dir.join(format!("{name}.txt"))).unwrap();
    let copied = fs::read_to_string(dir.join(format!("{name} - Copy.txt"))).unwrap();
    let _ = fs::remove_dir_all(format!(r"\\?\{}", s.path("dst")));
    assert_eq!((kept.as_str(), copied.as_str()), ("old", "new"));
}

#[test]
fn undoing_a_copy_recycles_it_and_redo_brings_it_back() {
    let s = Sandbox::with_recycle_bin("undo_copy");
    let a = s.write("src/a.txt", "one");
    let (_, records) = copy(&s.path("dst"), &[a]);
    undo(&records);
    assert!(!s.exists("dst/a.txt"));
    assert_eq!(s.read("src/a.txt"), "one");
    redo(&records);
    assert_eq!(s.read("dst/a.txt"), "one");
}

#[test]
fn a_recycled_folder_comes_back_with_its_contents() {
    let s = Sandbox::with_recycle_bin("recycle");
    s.write("src/f/sub/a.txt", "one");
    let f = s.path("src/f");
    com_delete_paths(no_window(), std::slice::from_ref(&f), false).unwrap();
    assert!(!s.exists("src/f"));
    undo(&[UndoRecord::recycle_delete(vec![f])]);
    assert_eq!(s.read("src/f/sub/a.txt"), "one");
}

#[test]
fn undoing_a_delete_restores_the_latest_version() {
    let s = Sandbox::with_recycle_bin("recycle_twice");
    for version in ["first", "second", "third"] {
        let a = s.write("src/a.txt", version);
        com_delete_paths(no_window(), &[a], false).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    undo(&[UndoRecord::recycle_delete(vec![s.path("src/a.txt")])]);
    assert_eq!(s.read("src/a.txt"), "third");
}

#[test]
fn permanent_delete_removes_only_the_given_paths() {
    let s = Sandbox::with_recycle_bin("permanent");
    let a = s.write("src/a.txt", "one");
    s.write("src/b.txt", "two");
    com_delete_paths(no_window(), &[a], true).unwrap();
    assert_eq!(s.names("src"), ["b.txt"]);
    let root = s.path("src").to_lowercase();
    let bin = enumerate_recycle_bin_entries().unwrap();
    assert!(!bin.iter().any(|e| e.type_label.to_lowercase() == root));
}

#[test]
fn drop_moves_on_the_same_drive_and_copies_with_ctrl() {
    let s = Sandbox::new("drop");
    let a = s.write("src/a.txt", "a");
    let b = s.write("src/b.txt", "b");
    drop_on(&s.path("dst"), &[a], false);
    drop_on(&s.path("dst"), &[b], true);
    assert_eq!(s.names("src"), ["b.txt"]);
    assert_eq!(s.names("dst"), ["a.txt", "b.txt"]);
}

#[test]
fn dropping_a_copy_replaces_a_file_with_the_same_name() {
    let s = Sandbox::new("drop_replace");
    let a = s.write("src/a.txt", "new");
    s.write("dst/a.txt", "old");
    drop_on(&s.path("dst"), &[a], true);
    assert_eq!(s.names("dst"), ["a.txt"]);
    assert_eq!(s.read("dst/a.txt"), "new");
}

#[test]
fn undoing_a_delete_does_not_overwrite_a_newer_file() {
    let s = Sandbox::with_recycle_bin("undo_delete_taken");
    let a = s.write("src/a.txt", "deleted");
    com_delete_paths(no_window(), std::slice::from_ref(&a), false).unwrap();
    s.write("src/a.txt", "newer");
    let result = execute_undo(no_window(), &UndoRecord::recycle_delete(vec![a]));
    assert!(result.is_err());
    assert_eq!(s.names("src"), ["a.txt"]);
    assert_eq!(s.read("src/a.txt"), "newer");
}

#[test]
fn a_report_tells_new_items_from_replaced_ones() {
    let s = Sandbox::new("report");
    let a = s.write("src/a.txt", "new");
    let b = s.write("src/b.txt", "b");
    s.write("dst/a.txt", "old");
    let report = paste(&s.path("dst"), &[a, b.clone()], true).unwrap();
    assert_eq!((report.moved, report.replaced), (2, 1));
    assert_eq!(report.undo, [UndoRecord::moved(vec![(b, s.path("dst/b.txt"))])]);
    assert_eq!(report.problem, None);
}

#[test]
fn a_locked_file_does_not_hide_what_was_copied() {
    let s = Sandbox::new("locked");
    let a = s.write("src/a.txt", "a");
    let b = s.write("src/b.txt", "b");
    let _lock = fs::OpenOptions::new().read(true).share_mode(0).open(&b).unwrap();
    let report = paste(&s.path("dst"), &[a, b], false).unwrap();
    assert_eq!(s.names("dst"), ["a.txt"]);
    assert_eq!(report.undo, [UndoRecord::copy(vec![s.path("dst/a.txt")])]);
    assert!(report.problem.is_some());
}

/// A folder whose files are too long for the Shell, and a way to reach them with `fs`.
fn long_dir(s: &Sandbox, rel: &str) -> (String, PathBuf) {
    let dir = s.path(&format!("{rel}/{}/{}", "d".repeat(100), "e".repeat(100)));
    let extended = PathBuf::from(format!(r"\\?\{dir}"));
    fs::create_dir_all(&extended).unwrap();
    (dir, extended)
}

fn long_name(c: &str) -> String {
    format!("{}.txt", c.repeat(60))
}

#[test]
fn undoing_a_rename_does_not_overwrite_a_newer_file_on_a_long_path() {
    let s = Sandbox::new("undo_rename_long");
    let (dir, extended) = long_dir(&s, "src");
    let (old, new) = (long_name("o"), long_name("n"));
    fs::write(extended.join(&new), "renamed").unwrap();
    fs::write(extended.join(&old), "newer").unwrap();
    let record = UndoRecord::rename(format!(r"{dir}\{old}"), format!(r"{dir}\{new}"));
    let result = execute_undo(no_window(), &record);
    let kept = fs::read_to_string(extended.join(&old)).unwrap();
    assert_eq!(kept, "newer");
    assert_eq!(fs::read_to_string(extended.join(&new)).unwrap(), "renamed");
    assert!(result.is_err());
}

#[test]
fn redoing_a_new_folder_does_not_adopt_an_unrelated_one() {
    let s = Sandbox::new("redo_folder");
    s.write("src/f/mine.txt", "mine");
    let result = execute_redo(no_window(), &UndoRecord::new_folder(s.path("src/f")));
    assert!(result.is_err());
}

#[test]
fn a_blocked_long_move_leaves_the_source_whole() {
    let s = Sandbox::new("move_long_locked");
    let (dir, extended) = long_dir(&s, "dst");
    let name = "f".repeat(60);
    s.write(&format!("src/{name}/a.txt"), "a");
    let b = s.write(&format!("src/{name}/b.txt"), "b");
    // Readable by others, but not movable.
    let _open = fs::OpenOptions::new().read(true).share_mode(1).open(&b).unwrap();
    let result = paste(&dir, &[s.path(&format!("src/{name}"))], true);
    assert_eq!(s.names(&format!("src/{name}")), ["a.txt", "b.txt"]);
    assert!(!extended.join(&name).exists());
    assert!(result.is_err());
}

#[test]
fn a_partly_undone_move_can_be_finished_later() {
    let s = Sandbox::new("undo_partly");
    let (a, b) = (s.write("src/a.txt", "a"), s.write("src/b.txt", "b"));
    let (_, records) = cut(&s.path("dst"), &[a, b]);
    let open = fs::OpenOptions::new().read(true).share_mode(1).open(s.path("dst/b.txt")).unwrap();
    let first = execute_undo(no_window(), &records[0]).unwrap();
    drop(open);
    assert_eq!((s.names("src"), s.names("dst")), (vec!["a.txt".into()], vec!["b.txt".into()]));
    execute_undo(no_window(), &first.left.unwrap()).unwrap();
    assert_eq!(s.names("src"), ["a.txt", "b.txt"]);
    execute_redo(no_window(), &first.done).unwrap();
    assert_eq!((s.names("src"), s.names("dst")), (vec!["b.txt".into()], vec!["a.txt".into()]));
}

#[test]
fn a_partly_restored_delete_keeps_the_rest_for_later() {
    let s = Sandbox::with_recycle_bin("restore_partly");
    let a = s.write("src/a.txt", "a");
    com_delete_paths(no_window(), std::slice::from_ref(&a), false).unwrap();
    let missing = s.path("src/never_deleted.txt");
    let record = UndoRecord::recycle_delete(vec![a.clone(), missing.clone()]);
    let result = execute_undo(no_window(), &record).unwrap();
    assert_eq!(result.done, UndoRecord::recycle_delete(vec![a]));
    assert_eq!(result.left, Some(UndoRecord::recycle_delete(vec![missing])));
}

#[test]
fn rename_refuses_a_taken_name_but_allows_a_change_of_case() {
    let s = Sandbox::new("rename");
    let a = s.write("src/a.txt", "a");
    s.write("src/b.txt", "b");
    assert!(com_rename_item(no_window(), &a, "b.txt").is_err());
    assert_eq!((s.read("src/a.txt"), s.read("src/b.txt")), ("a".into(), "b".into()));
    com_rename_item(no_window(), &a, "A.txt").unwrap();
    assert_eq!(s.names("src"), ["A.txt", "b.txt"]);
}
