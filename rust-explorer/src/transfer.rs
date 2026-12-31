//! Pasting and dropping files into a folder.

use crate::nav::{
    is_same_parent, is_self_or_descendant, maybe_extended_path, same_drive,
    strip_extended_length_prefix,
};
use crate::undo::win::{com_copy_or_move_pairs, needs_long_path, ComScope, Conflict};
use crate::undo::UndoRecord;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};

/// What a paste or drop did. Part of it can succeed even when `problem` is set.
#[derive(Debug, Default)]
pub struct TransferReport {
    pub moved: usize,
    pub copied: usize,
    /// Items that replaced, or merged into, something already there. Undo leaves
    /// these alone: reversing them would also remove what was there before.
    pub replaced: usize,
    pub undo: Vec<UndoRecord>,
    pub problem: Option<String>,
}

impl TransferReport {
    fn run(
        &mut self,
        hwnd: HWND,
        pairs: &[(String, String)],
        is_move: bool,
        conflict: Conflict,
    ) -> Result<(), String> {
        let result = com_copy_or_move_pairs(hwnd, pairs, is_move, conflict)?;
        let count = result.done.len();
        let (replaced, fresh): (Vec<_>, Vec<_>) = result.done.into_iter().partition(|t| t.replaced);
        self.replaced += replaced.len();
        if is_move {
            self.moved += count;
            self.undo.push(UndoRecord::moved(
                fresh.into_iter().map(|t| (t.src, t.dst)).collect(),
            ));
        } else {
            self.copied += count;
            self.undo
                .push(UndoRecord::copy(fresh.into_iter().map(|t| t.dst).collect()));
        }
        self.undo.retain(|r| !r.is_empty_noop());
        if self.problem.is_none() {
            self.problem = result.problem;
        }
        Ok(())
    }
}

/// Copies or moves `sources` into `dest_dir`. `conflict` decides what happens when a
/// name is already taken; pasting a copy next to its original makes a "- Copy" instead.
pub fn paste_files(
    hwnd: HWND,
    dest_dir: &str,
    sources: &[String],
    is_move: bool,
    conflict: Conflict,
) -> Result<TransferReport, String> {
    let mut targets = Targets::new(dest_dir)?;
    let mut report = TransferReport::default();
    let mut pairs: Vec<(String, String)> = Vec::new();
    for src in existing(sources) {
        if is_self_or_descendant(&src, &targets.dir) {
            report.problem = Some("Cannot paste a folder into itself".to_string());
            continue;
        }
        if is_move && is_same_parent(&src, &targets.dir) {
            continue;
        }
        if let Some(dst) = targets.claim(&src) {
            pairs.push((src, dst));
        }
    }
    report.run(hwnd, &pairs, is_move, conflict)?;
    Ok(report)
}

/// Whether dropping `src` into `dest_dir` moves it. Ctrl copies and Shift moves; otherwise it
/// moves within a drive and copies to another one, like Windows does.
fn drop_moves(src: &str, dest_dir: &str, ctrl_held: bool, shift_held: bool) -> bool {
    if ctrl_held != shift_held {
        shift_held
    } else {
        same_drive(src, dest_dir)
    }
}

/// What `drop_files` would do, for the mouse pointer. Says "move" only if every source moves.
pub fn drop_effect(sources: &[String], dest_dir: &str, ctrl_held: bool, shift_held: bool) -> DROPEFFECT {
    let moves = !sources.is_empty()
        && sources.iter().all(|src| drop_moves(src, dest_dir, ctrl_held, shift_held));
    if moves {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    }
}

/// Drops files into `dest_dir` using Windows Explorer semantics: Ctrl forces Copy, Shift
/// forces Move, default Moves on same drive and Copies across drives. Skips
/// self/descendant drops and same-parent moves.
pub fn drop_files(
    hwnd: HWND,
    dest_dir: &str,
    sources: &[String],
    ctrl_held: bool,
    shift_held: bool,
    conflict: Conflict,
) -> Result<TransferReport, String> {
    let mut targets = Targets::new(dest_dir)?;
    let mut move_pairs: Vec<(String, String)> = Vec::new();
    let mut copy_pairs: Vec<(String, String)> = Vec::new();
    for src in existing(sources) {
        if is_self_or_descendant(&src, &targets.dir) {
            continue;
        }
        let is_move = drop_moves(&src, &targets.dir, ctrl_held, shift_held);
        if is_move && is_same_parent(&src, &targets.dir) {
            continue;
        }
        if let Some(dst) = targets.claim(&src) {
            if is_move {
                move_pairs.push((src, dst));
            } else {
                copy_pairs.push((src, dst));
            }
        }
    }
    let mut report = TransferReport::default();
    report.run(hwnd, &move_pairs, true, conflict)?;
    if let Err(e) = report.run(hwnd, &copy_pairs, false, conflict) {
        // Keep the finished moves, so they can still be undone.
        if report.moved == 0 {
            return Err(e);
        }
        report.problem = Some(e);
    }
    Ok(report)
}

/// Puts a shortcut to every source in `dest_dir`. Returns those it made, and what stopped it.
pub fn create_shortcuts(dest_dir: &str, sources: &[String]) -> (Vec<String>, Option<String>) {
    let _com = ComScope::enter();
    let dest_dir = strip_extended_length_prefix(dest_dir);
    let mut made = Vec::new();
    for src in existing(sources) {
        let name = Path::new(&src).file_name().map(|name| name.to_string_lossy().into_owned());
        // A drive has no name, only a letter.
        let name = name.unwrap_or_else(|| src.chars().take(1).collect());
        let path = (1..)
            .map(|n| if n == 1 { String::new() } else { format!(" ({n})") })
            .map(|number| Path::new(&dest_dir).join(format!("{name} - Shortcut{number}.lnk")))
            .map(|path| path.to_string_lossy().into_owned())
            .find(|path| !path_exists(path))
            .unwrap_or_default();
        if let Err(e) = save_shortcut(&src, &path) {
            return (made, Some(format!("Cannot create a shortcut: {}", e.message())));
        }
        made.push(path);
    }
    (made, None)
}

fn save_shortcut(target: &str, shortcut: &str) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target))?;
        if let Some(folder) = Path::new(target).parent() {
            link.SetWorkingDirectory(&HSTRING::from(folder.as_os_str()))?;
        }
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(shortcut), true)
    }
}

/// What a shortcut points to.
pub fn shortcut_target(shortcut: &str) -> Option<String> {
    let _com = ComScope::enter();
    let mut path = [0u16; 1024];
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(shortcut), STGM_READ).ok()?;
        link.GetPath(&mut path, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).ok()?;
    }
    let len = path.iter().position(|&c| c == 0)?;
    Some(String::from_utf16_lossy(&path[..len]))
}

fn existing(sources: &[String]) -> impl Iterator<Item = String> + '_ {
    sources
        .iter()
        .map(|s| strip_extended_length_prefix(s))
        .filter(|s| path_exists(s))
}

fn path_exists(path: &str) -> bool {
    Path::new(&maybe_extended_path(path)).exists()
}

/// Picks destination paths for one batch, so two sources never share one.
struct Targets {
    dir: String,
    claimed: HashSet<String>,
}

impl Targets {
    fn new(dest_dir: &str) -> Result<Self, String> {
        if !Path::new(&maybe_extended_path(dest_dir)).is_dir() {
            return Err("Destination is not a directory".to_string());
        }
        Ok(Self {
            dir: strip_extended_length_prefix(dest_dir),
            claimed: HashSet::new(),
        })
    }

    fn claim(&mut self, src: &str) -> Option<String> {
        let name = Path::new(src).file_name()?;
        let plain = Path::new(&self.dir).join(name).to_string_lossy().to_string();
        // The shell cannot ask about paths this long, so those never replace anything.
        let keep_both = is_same_parent(src, &self.dir)
            || self.claimed.contains(&plain.to_lowercase())
            || needs_long_path(src)
            || needs_long_path(&plain);
        let dst = if keep_both {
            self.free_name(name).to_string_lossy().to_string()
        } else {
            plain
        };
        self.claimed.insert(dst.to_lowercase());
        Some(dst)
    }

    fn free_name(&self, name: &OsStr) -> PathBuf {
        let dir = Path::new(&self.dir);
        let is_free = |path: &PathBuf| {
            let s = path.to_string_lossy();
            !self.claimed.contains(&s.to_lowercase()) && !path_exists(&s)
        };
        let plain = dir.join(name);
        if is_free(&plain) {
            return plain;
        }
        let name = name.to_string_lossy();
        let p = Path::new(name.as_ref());
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(name.as_ref());
        let ext = match p.extension().and_then(|e| e.to_str()) {
            Some(e) if !e.is_empty() => format!(".{e}"),
            _ => String::new(),
        };
        (1u32..)
            .map(|i| match i {
                1 => dir.join(format!("{stem} - Copy{ext}")),
                _ => dir.join(format!("{stem} - Copy ({i}){ext}")),
            })
            .find(is_free)
            .expect("some numbered name is free")
    }
}
