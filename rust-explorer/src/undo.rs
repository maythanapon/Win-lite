use std::collections::VecDeque;

pub const MAX_UNDO_ENTRIES: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoAction {
    Rename { old_path: String, new_path: String },
    NewFolder { path: String },
    Copy { created_paths: Vec<String> },
    Move { items: Vec<(String, String)> }, // (original_src, current_dest)
    RecycleDelete { original_paths: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoRecord {
    pub label: String,
    pub action: UndoAction,
}

impl UndoRecord {
    pub fn rename(old_path: String, new_path: String) -> Self {
        let old_name = file_name_part(&old_path);
        let new_name = file_name_part(&new_path);
        Self {
            label: format!("Rename {old_name} -> {new_name}"),
            action: UndoAction::Rename { old_path, new_path },
        }
    }

    pub fn new_folder(path: String) -> Self {
        let name = file_name_part(&path);
        Self {
            label: format!("New folder {name}"),
            action: UndoAction::NewFolder { path },
        }
    }

    pub fn copy(created_paths: Vec<String>) -> Self {
        let n = created_paths.len();
        Self {
            label: format!("Copy {n} item(s)"),
            action: UndoAction::Copy { created_paths },
        }
    }

    pub fn moved(items: Vec<(String, String)>) -> Self {
        let n = items.len();
        Self {
            label: format!("Move {n} item(s)"),
            action: UndoAction::Move { items },
        }
    }

    pub fn recycle_delete(original_paths: Vec<String>) -> Self {
        let n = original_paths.len();
        Self {
            label: format!("Delete {n} item(s)"),
            action: UndoAction::RecycleDelete { original_paths },
        }
    }

    pub fn is_empty_noop(&self) -> bool {
        match &self.action {
            UndoAction::Rename { old_path, new_path } => old_path == new_path,
            UndoAction::NewFolder { path } => path.is_empty(),
            UndoAction::Copy { created_paths } => created_paths.is_empty(),
            UndoAction::Move { items } => items.is_empty(),
            UndoAction::RecycleDelete { original_paths } => original_paths.is_empty(),
        }
    }
}

fn file_name_part(path: &str) -> &str {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
}

/// Bounded LIFO stack of reversible file operations for in-app `Ctrl+Z` undo / `Ctrl+Y` redo.
#[derive(Debug, Clone)]
pub struct UndoStack {
    capacity: usize,
    entries: VecDeque<UndoRecord>,
    redo_entries: VecDeque<UndoRecord>,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self::new(MAX_UNDO_ENTRIES)
    }
}

impl UndoStack {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: VecDeque::with_capacity(cap.min(64)),
            redo_entries: VecDeque::with_capacity(cap.min(64)),
        }
    }

    pub fn push(&mut self, record: UndoRecord) {
        if record.is_empty_noop() {
            return;
        }
        self.redo_entries.clear();
        self.push_undo_keep_redo(record);
    }

    pub fn push_undo_keep_redo(&mut self, record: UndoRecord) {
        if record.is_empty_noop() {
            return;
        }
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(record);
    }

    pub fn push_redo(&mut self, record: UndoRecord) {
        if record.is_empty_noop() {
            return;
        }
        if self.redo_entries.len() >= self.capacity {
            self.redo_entries.pop_front();
        }
        self.redo_entries.push_back(record);
    }

    pub fn pop(&mut self) -> Option<UndoRecord> {
        self.entries.pop_back()
    }

    pub fn pop_redo(&mut self) -> Option<UndoRecord> {
        self.redo_entries.pop_back()
    }

    pub fn peek_label(&self) -> Option<&str> {
        self.entries.back().map(|r| r.label.as_str())
    }

    pub fn peek_redo_label(&self) -> Option<&str> {
        self.redo_entries.back().map(|r| r.label.as_str())
    }

    pub fn can_undo(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.redo_entries.clear();
    }
}

#[cfg(windows)]
pub mod win {
    use super::*;
    use crate::model::{format_unix_timestamp, FileEntry};
    use crate::nav::{local_utc_offset_secs, maybe_extended_path, strip_extended_length_prefix};
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::fs;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use windows::core::{implement, GUID, HRESULT, PCSTR, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_NOT_SAME_DEVICE, HWND};
    use windows::Win32::Storage::FileSystem::{
        CopyFileW, MoveFileExW, FILE_ATTRIBUTE_DIRECTORY, MOVE_FILE_FLAGS,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
    use windows::Win32::System::SystemServices::SFGAO_FOLDER;
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, BHID_SFUIObject, FOLDERID_RecycleBinFolder, FileOperation, IContextMenu,
        IEnumShellItems, IFileOperation, IFileOperationProgressSink,
        IFileOperationProgressSink_Impl, IShellItem, IShellItem2, SHCreateItemFromParsingName,
        SHGetKnownFolderItem, CMF_NORMAL, CMINVOKECOMMANDINFO, COPYENGINE_E_USER_CANCELLED,
        COPYENGINE_S_PENDING, COPYENGINE_S_USER_IGNORED,
        FILEOPERATION_FLAGS,
        FOFX_ADDUNDORECORD, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI,
        FOF_WANTNUKEWARNING,
        KF_FLAG_DEFAULT, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH,
        SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEEDITING,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, SW_SHOWNORMAL};

    const PKEY_RECYCLE_DELETED_FROM: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
        pid: 2,
    };
    const PKEY_RECYCLE_DATE_DELETED: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
        pid: 3,
    };
    const PKEY_SIZE: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
        pid: 12,
    };

    pub(crate) struct ComScope(bool);

    impl ComScope {
        pub(crate) fn enter() -> Self {
            let ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
            Self(ok)
        }
    }

    impl Drop for ComScope {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub(crate) fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub(crate) unsafe fn take_pwstr(pw: PWSTR) -> String {
        if pw.0.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *pw.0.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(pw.0, len));
        CoTaskMemFree(Some(pw.0 as *const _));
        s
    }

    fn shell_item_from_path(path: &str) -> Result<IShellItem, String> {
        let clean = strip_extended_length_prefix(path);
        let wide = to_wide(&clean);
        unsafe {
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                .map_err(|e| format!("Cannot resolve shell item '{clean}': {e}"))
        }
    }

    fn create_file_op(hwnd: HWND, flags: FILEOPERATION_FLAGS) -> Result<IFileOperation, String> {
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
                .map_err(|e| format!("CoCreateInstance(FileOperation) failed: {e}"))?;
            if !hwnd.0.is_null() {
                let _ = op.SetOwnerWindow(hwnd);
            }
            op.SetOperationFlags(flags)
                .map_err(|e| format!("SetOperationFlags failed: {e}"))?;
            Ok(op)
        }
    }

    const FOFX_RECYCLEONDELETE: FILEOPERATION_FLAGS = FILEOPERATION_FLAGS(0x0008_0000);
    const CMIC_MASK_FLAG_NO_UI: u32 = 0x0000_0400;

    /// Moves or renames within one volume, failing if `dst` exists. `fs::rename` would
    /// replace it.
    fn move_no_replace(src: &str, dst: &str) -> windows::core::Result<()> {
        let src = to_wide(&maybe_extended_path(src));
        let dst = to_wide(&maybe_extended_path(dst));
        unsafe {
            MoveFileExW(PCWSTR(src.as_ptr()), PCWSTR(dst.as_ptr()), MOVE_FILE_FLAGS(0))
        }
    }

    /// Copies into a path that must not exist yet, so nothing is replaced or merged.
    fn copy_recursive_long(src: &Path, dst: &Path) -> Result<(), String> {
        let src_ext = PathBuf::from(maybe_extended_path(&src.to_string_lossy()));
        let dst_ext = PathBuf::from(maybe_extended_path(&dst.to_string_lossy()));
        let meta = fs::symlink_metadata(&src_ext)
            .map_err(|e| format!("Failed inspecting {}: {e}", src.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("Skipping symlink during long-path copy: {}", src.display()));
        }
        if meta.is_dir() {
            fs::create_dir(&dst_ext)
                .map_err(|e| format!("Failed creating {}: {e}", dst.display()))?;
            let unreadable = |e: std::io::Error| format!("Failed reading {}: {e}", src.display());
            for entry in fs::read_dir(&src_ext).map_err(unreadable)? {
                let entry = entry.map_err(unreadable)?;
                copy_recursive_long(&entry.path(), &dst.join(entry.file_name()))?;
            }
            Ok(())
        } else {
            let from = to_wide(&src_ext.to_string_lossy());
            let to = to_wide(&dst_ext.to_string_lossy());
            unsafe { CopyFileW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), true) }
                .map_err(|e| format!("Failed copying {}: {e}", src.display()))
        }
    }

    /// Deletes files/folders via COM `IFileOperation` (Recycle Bin when `!permanent`).
    pub fn com_delete_paths(hwnd: HWND, paths: &[String], permanent: bool) -> Result<(), String> {
        if paths.is_empty() {
            return Ok(());
        }
        let _com = ComScope::enter();
        let flags = if permanent {
            FOF_NOCONFIRMATION | FOF_NOERRORUI
        } else {
            // Without the warning, a drive that has no Recycle Bin deletes for good.
            FOF_ALLOWUNDO
                | FOFX_ADDUNDORECORD
                | FOFX_RECYCLEONDELETE
                | FOF_NOCONFIRMATION
                | FOF_WANTNUKEWARNING
                | FOF_NOERRORUI
        };

        let mut long_fallback: Vec<String> = Vec::new();
        let op = create_file_op(hwnd, flags)?;
        let mut queued = 0usize;

        for p in paths {
            let clean = strip_extended_length_prefix(p);
            if !permanent && clean.starts_with("\\\\") {
                return Err(
                    "Recycle Bin is not supported for network/WSL paths; use Shift+Delete"
                        .to_string(),
                );
            }
            if clean.encode_utf16().count() >= 255 {
                if !permanent {
                    return Err(
                        "Cannot move >260-char path to Recycle Bin; use Shift+Delete".to_string(),
                    );
                }
                long_fallback.push(p.clone());
                continue;
            }
            match shell_item_from_path(&clean) {
                Ok(item) => unsafe {
                    op.DeleteItem(&item, None)
                        .map_err(|e| format!("DeleteItem failed for {clean}: {e}"))?;
                    queued += 1;
                },
                Err(e) => {
                    if Path::new(&maybe_extended_path(p)).exists() {
                        if !permanent {
                            return Err(
                                "Cannot move path to Recycle Bin; use Shift+Delete".to_string(),
                            );
                        }
                        long_fallback.push(p.clone());
                    } else {
                        return Err(e);
                    }
                }
            }
        }

        if queued > 0 {
            unsafe {
                op.PerformOperations()
                    .map_err(|e| format!("Delete PerformOperations failed: {e}"))?;
                if op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false) {
                    return Err("Delete cancelled".to_string());
                }
            }
        }

        for p in long_fallback {
            let ext = maybe_extended_path(&p);
            let path = Path::new(&ext);
            if path.is_dir() {
                fs::remove_dir_all(path).map_err(|e| format!("Delete failed: {e}"))?;
            } else if path.exists() {
                fs::remove_file(path).map_err(|e| format!("Delete failed: {e}"))?;
            }
        }

        Ok(())
    }

    /// Renames a file or folder via COM `IFileOperation` with `FOF_ALLOWUNDO | FOFX_ADDUNDORECORD`.
    pub fn com_rename_item(hwnd: HWND, old_path: &str, new_name: &str) -> Result<String, String> {
        let clean_name = new_name.trim();
        if clean_name.is_empty() || clean_name.contains(['\\', '/']) {
            return Err("Invalid file name".to_string());
        }
        let old_clean = strip_extended_length_prefix(old_path);
        let old_p = Path::new(&old_clean);
        let Some(parent) = old_p.parent() else {
            return Err("Cannot resolve parent directory".to_string());
        };
        let new_path = parent.join(clean_name);
        let new_path_str = new_path.to_string_lossy().to_string();
        if new_path == old_p {
            return Ok(old_clean);
        }
        // A change of case only finds the item itself.
        if new_path_str.to_lowercase() != old_clean.to_lowercase() && path_exists(&new_path_str) {
            return Err(format!("\"{clean_name}\" already exists here"));
        }

        let _com = ComScope::enter();
        if old_clean.len() < 255 && new_path_str.len() < 255 {
            if let Ok(item) = shell_item_from_path(&old_clean) {
                let flags = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI;
                let op = create_file_op(hwnd, flags)?;
                let name_w = to_wide(clean_name);
                unsafe {
                    op.RenameItem(&item, PCWSTR(name_w.as_ptr()), None)
                        .map_err(|e| format!("RenameItem failed: {e}"))?;
                    op.PerformOperations()
                        .map_err(|e| format!("Rename failed: {e}"))?;
                    if op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false) {
                        return Err("Rename cancelled".to_string());
                    }
                }
                return Ok(new_path_str);
            }
        }

        move_no_replace(&old_clean, &new_path_str)
        .map_err(|e| format!("Rename failed: {e}"))?;
        Ok(new_path_str)
    }

    /// Creates a unique new folder inside `dir` using COM `IFileOperation::NewItem`.
    pub fn com_new_folder(hwnd: HWND, dir: &str) -> Result<String, String> {
        let dir_clean = strip_extended_length_prefix(dir);
        let base_clean = Path::new(&dir_clean);
        let mut folder_name = "New folder".to_string();
        let mut n = 2usize;
        loop {
            let candidate = base_clean.join(&folder_name);
            let candidate_ext = maybe_extended_path(&candidate.to_string_lossy());
            if !Path::new(&candidate_ext).exists() {
                break;
            }
            folder_name = format!("New folder ({n})");
            n += 1;
        }
        let target_clean = base_clean
            .join(&folder_name)
            .to_string_lossy()
            .to_string();

        let _com = ComScope::enter();
        if target_clean.encode_utf16().count() < 255 {
            if let Ok(parent_item) = shell_item_from_path(&dir_clean) {
                let flags = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI;
                let op = create_file_op(hwnd, flags)?;
                let name_w = to_wide(&folder_name);
                unsafe {
                    op.NewItem(
                        &parent_item,
                        FILE_ATTRIBUTE_DIRECTORY.0,
                        PCWSTR(name_w.as_ptr()),
                        PCWSTR::null(),
                        None,
                    )
                    .map_err(|e| format!("NewItem failed: {e}"))?;
                    op.PerformOperations()
                        .map_err(|e| format!("Create folder failed: {e}"))?;
                    if op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false) {
                        return Err("Create folder cancelled".to_string());
                    }
                }
                return Ok(target_clean);
            }
        }

        fs::create_dir(maybe_extended_path(&target_clean))
            .map_err(|e| format!("Cannot create folder: {e}"))?;
        Ok(target_clean)
    }

    /// What to do when a copied or moved item meets an existing one with the same name.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Conflict {
        /// Let the user choose in the Windows "Replace or Skip Files" window.
        Ask,
        /// Replace files and merge folders without asking.
        Replace,
    }

    /// One item that was copied or moved.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Transferred {
        pub src: String,
        /// Where it ended up, which differs from the request after "keep both".
        pub dst: String,
        /// Something with this path was already there.
        pub replaced: bool,
    }

    #[derive(Debug, Default)]
    pub struct TransferOutcome {
        pub done: Vec<Transferred>,
        /// Why some of the items are missing from `done`.
        pub problem: Option<String>,
    }

    /// True for paths the Shell cannot handle, which go through `std::fs` instead.
    pub fn needs_long_path(path: &str) -> bool {
        path.encode_utf16().count() >= 255
    }

    fn path_exists(path: &str) -> bool {
        Path::new(&maybe_extended_path(path)).exists()
    }

    const SKIPPED: &str = "Some items were skipped or cancelled";

    struct Finished {
        src_key: String,
        dst: Option<String>,
        result: HRESULT,
    }

    /// Whether an item's result means it was really copied or moved.
    fn was_transferred(result: HRESULT) -> bool {
        result.is_ok() && result != COPYENGINE_S_USER_IGNORED && result != COPYENGINE_S_PENDING
    }

    fn describe_failure(result: HRESULT) -> String {
        if result == COPYENGINE_E_USER_CANCELLED {
            return SKIPPED.to_string();
        }
        format!("File operation failed: {}", windows::core::Error::from(result))
    }

    /// Records how each item ended, because a user can skip or rename single items.
    #[implement(IFileOperationProgressSink)]
    struct TransferSink(Rc<RefCell<Vec<Finished>>>);

    impl TransferSink_Impl {
        fn record(&self, src: Option<&IShellItem>, result: HRESULT, created: Option<&IShellItem>) {
            let path = |item: &IShellItem| unsafe {
                item.GetDisplayName(SIGDN_FILESYSPATH).ok().map(|p| take_pwstr(p))
            };
            if let Some(src) = src.and_then(path) {
                self.0.borrow_mut().push(Finished {
                    src_key: norm_key(&src),
                    dst: created.and_then(path),
                    result,
                });
            }
        }
    }

    #[allow(non_snake_case)]
    impl IFileOperationProgressSink_Impl for TransferSink_Impl {
        fn StartOperations(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreRenameItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostRenameItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: &PCWSTR,
            _: HRESULT,
            _: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreMoveItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: Option<&IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostMoveItem(
            &self,
            _: u32,
            src: Option<&IShellItem>,
            _: Option<&IShellItem>,
            _: &PCWSTR,
            result: HRESULT,
            created: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            self.record(src, result, created);
            Ok(())
        }
        fn PreCopyItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: Option<&IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostCopyItem(
            &self,
            _: u32,
            src: Option<&IShellItem>,
            _: Option<&IShellItem>,
            _: &PCWSTR,
            result: HRESULT,
            created: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            self.record(src, result, created);
            Ok(())
        }
        fn PreDeleteItem(&self, _: u32, _: Option<&IShellItem>) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostDeleteItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: HRESULT,
            _: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PreNewItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: &PCWSTR,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn PostNewItem(
            &self,
            _: u32,
            _: Option<&IShellItem>,
            _: &PCWSTR,
            _: &PCWSTR,
            _: u32,
            _: HRESULT,
            _: Option<&IShellItem>,
        ) -> windows::core::Result<()> {
            Ok(())
        }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResetTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn PauseTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
        fn ResumeTimer(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    /// Copies or moves `(src_path, dest_full_path)` pairs via COM `IFileOperation`
    /// (`FOF_ALLOWUNDO | FOFX_ADDUNDORECORD`), reporting what really happened to each.
    pub fn com_copy_or_move_pairs(
        hwnd: HWND,
        pairs: &[(String, String)],
        is_move: bool,
        conflict: Conflict,
    ) -> Result<TransferOutcome, String> {
        let mut outcome = TransferOutcome::default();
        if pairs.is_empty() {
            return Ok(outcome);
        }
        let _com = ComScope::enter();
        let mut flags = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI;
        if conflict == Conflict::Replace {
            flags |= FOF_NOCONFIRMATION;
        }
        let op = create_file_op(hwnd, flags)?;
        let mut cancelled = false;
        let mut com_pairs: Vec<Transferred> = Vec::new();
        let mut long_pairs: Vec<(String, String)> = Vec::new();

        for (src, dst) in pairs {
            let src_clean = strip_extended_length_prefix(src);
            let dst_clean = strip_extended_length_prefix(dst);
            if !path_exists(&src_clean) {
                continue;
            }
            if needs_long_path(&src_clean) || needs_long_path(&dst_clean) {
                long_pairs.push((src_clean, dst_clean));
                continue;
            }
            let dst_p = Path::new(&dst_clean);
            let Some(dst_parent) = dst_p.parent() else {
                continue;
            };
            let Some(dst_name) = dst_p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let src_item = shell_item_from_path(&src_clean);
            let dst_folder = shell_item_from_path(&dst_parent.to_string_lossy());
            match (src_item, dst_folder) {
                (Ok(si), Ok(df)) => {
                    let name_w = to_wide(dst_name);
                    unsafe {
                        if is_move {
                            op.MoveItem(&si, &df, PCWSTR(name_w.as_ptr()), None)
                                .map_err(|e| format!("MoveItem failed: {e}"))?;
                        } else {
                            op.CopyItem(&si, &df, PCWSTR(name_w.as_ptr()), None)
                                .map_err(|e| format!("CopyItem failed: {e}"))?;
                        }
                    }
                    let replaced = path_exists(&dst_clean);
                    com_pairs.push(Transferred { src: src_clean, dst: dst_clean, replaced });
                }
                _ => {
                    long_pairs.push((src_clean, dst_clean));
                }
            }
        }

        let requested = com_pairs.len() + long_pairs.len();
        if !com_pairs.is_empty() {
            let finished = Rc::new(RefCell::new(Vec::new()));
            let sink: IFileOperationProgressSink = TransferSink(finished.clone()).into();
            unsafe {
                let cookie = op
                    .Advise(&sink)
                    .map_err(|e| format!("File operation failed: {e}"))?;
                if let Err(e) = op.PerformOperations() {
                    cancelled = e.code() == COPYENGINE_E_USER_CANCELLED;
                    outcome.problem = Some(describe_failure(e.code()));
                } else if op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false) {
                    outcome.problem = Some(SKIPPED.to_string());
                }
                let _ = op.Unadvise(cookie);
            }
            let finished = finished.borrow();
            cancelled |= finished.iter().any(|f| f.result == COPYENGINE_E_USER_CANCELLED);
            for mut item in com_pairs {
                let key = norm_key(&item.src);
                let Some(end) = finished.iter().rev().find(|f| f.src_key == key) else {
                    continue;
                };
                if end.result.is_err() {
                    outcome.problem.get_or_insert_with(|| describe_failure(end.result));
                }
                if !was_transferred(end.result) {
                    continue;
                }
                if let Some(actual) = &end.dst {
                    if norm_key(actual) != norm_key(&item.dst) {
                        item.dst = actual.clone();
                        item.replaced = false;
                    }
                }
                outcome.done.push(item);
            }
        }

        if cancelled {
            long_pairs.clear();
        }
        for (src, dst) in long_pairs {
            let result = if path_exists(&dst) {
                Err(format!("Already exists: {dst}"))
            } else {
                transfer_long(&src, &dst, is_move)
            };
            match result {
                Ok(()) => outcome.done.push(Transferred { src, dst, replaced: false }),
                Err(e) => outcome.problem = Some(e),
            }
        }

        if outcome.done.len() < requested {
            outcome.problem.get_or_insert_with(|| SKIPPED.to_string());
        }
        match outcome.problem {
            Some(e) if outcome.done.is_empty() => Err(e),
            _ => Ok(outcome),
        }
    }

    fn transfer_long(src: &str, dst: &str, is_move: bool) -> Result<(), String> {
        if is_move {
            match move_no_replace(src, dst) {
                Ok(()) => return Ok(()),
                Err(e) if e.code() == ERROR_NOT_SAME_DEVICE.to_hresult() => {}
                Err(e) => return Err(format!("Failed moving {src}: {e}")),
            }
        }
        copy_recursive_long(Path::new(src), Path::new(dst))?;
        if !is_move {
            return Ok(());
        }
        let src_ext = PathBuf::from(maybe_extended_path(src));
        if src_ext.is_dir() {
            fs::remove_dir_all(&src_ext).map_err(|e| e.to_string())
        } else {
            fs::remove_file(&src_ext).map_err(|e| e.to_string())
        }
    }

    /// What an undo or redo did.
    #[derive(Debug)]
    pub struct Reversal {
        pub note: String,
        pub select: Option<String>,
        /// The part that worked, which can now be reversed the other way.
        pub done: UndoRecord,
        /// The part that did not, which can be tried again.
        pub left: Option<UndoRecord>,
    }

    impl Reversal {
        fn whole(note: String, select: Option<String>, record: &UndoRecord) -> Self {
            Self { note, select, done: record.clone(), left: None }
        }

        /// Splits `items` by whether each one worked.
        fn split<T: Clone>(
            verb: &str,
            items: &[T],
            worked: &[bool],
            select: Option<String>,
            record: impl Fn(Vec<T>) -> UndoRecord,
        ) -> Self {
            let part = |keep: bool| -> Vec<T> {
                let both = items.iter().zip(worked);
                both.filter(|(_, w)| **w == keep).map(|(i, _)| i.clone()).collect()
            };
            let (done, left) = (part(true), part(false));
            let mut note = format!("{verb} ({} item(s))", done.len());
            if !left.is_empty() {
                note.push_str(&format!(" - {} left, try again", left.len()));
            }
            Self {
                note,
                select,
                done: record(done),
                left: (!left.is_empty()).then(|| record(left)),
            }
        }
    }

    /// Moves items for undo and redo, returning which ones worked. Does nothing at all if
    /// a destination is taken, so a file made since then is never overwritten.
    fn move_back(hwnd: HWND, pairs: &[(String, String)]) -> Result<Vec<bool>, String> {
        if let Some((_, taken)) = pairs.iter().find(|(_, dst)| path_exists(dst)) {
            return Err(format!("Another item is already at {taken}; nothing was moved"));
        }
        let outcome = com_copy_or_move_pairs(hwnd, pairs, true, Conflict::Ask)?;
        if outcome.done.is_empty() {
            return Err("The items are no longer there".to_string());
        }
        let done: Vec<String> = outcome.done.iter().map(|t| norm_key(&t.src)).collect();
        Ok(pairs.iter().map(|(src, _)| done.contains(&norm_key(src))).collect())
    }

    /// Restores recycled items matching `original_paths` from the Windows Recycle Bin
    /// via `FOLDERID_RecycleBinFolder` and the Shell `"undelete"` verb. When a path was
    /// deleted more than once, the latest one comes back. Does nothing at all if
    /// something is already at one of the paths. Returns which ones were restored.
    pub fn restore_from_recycle_bin(
        hwnd: HWND,
        original_paths: &[String],
    ) -> Result<Vec<bool>, String> {
        if original_paths.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(taken) = original_paths.iter().find(|p| path_exists(p)) {
            return Err(format!("Another item is already at {taken}; nothing was restored"));
        }
        let _com = ComScope::enter();
        let wanted: Vec<String> = original_paths.iter().map(|p| norm_key(p)).collect();

        let bin_item: IShellItem = unsafe {
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| format!("Cannot open Recycle Bin: {e}"))?
        };
        let enum_items: IEnumShellItems = unsafe {
            bin_item
                .BindToHandler(None, &BHID_EnumItems)
                .map_err(|e| format!("Cannot enumerate Recycle Bin: {e}"))?
        };

        let mut latest: Vec<Option<(u64, IShellItem)>> = vec![None; wanted.len()];

        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            let hr = unsafe { enum_items.Next(&mut batch, Some(&mut fetched)) };
            if hr.is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else {
                continue;
            };

            let Ok(item2) = windows::core::Interface::cast::<IShellItem2>(&item) else {
                continue;
            };
            let orig_dir = unsafe {
                match item2.GetString(&PKEY_RECYCLE_DELETED_FROM) {
                    Ok(pw) => take_pwstr(pw),
                    Err(_) => continue,
                }
            };
            let name = unsafe {
                match item
                    .GetDisplayName(SIGDN_PARENTRELATIVEEDITING)
                    .or_else(|_| item.GetDisplayName(SIGDN_NORMALDISPLAY))
                {
                    Ok(pw) => take_pwstr(pw),
                    Err(_) => continue,
                }
            };

            let key = norm_key(&Path::new(&orig_dir).join(&name).to_string_lossy());
            let Some(pos) = wanted.iter().position(|w| *w == key) else {
                continue;
            };
            let deleted = deleted_ticks(&item, &item2);
            if latest[pos].as_ref().map_or(true, |(best, _)| deleted > *best) {
                latest[pos] = Some((deleted, item));
            }
        }

        let restored: Vec<bool> = latest
            .iter()
            .map(|found| match found {
                Some((_, item)) => unsafe { invoke_undelete_verb(hwnd, item) }.is_ok(),
                None => false,
            })
            .collect();

        if !restored.contains(&true) {
            Err("Could not find deleted item(s) in Recycle Bin to restore".to_string())
        } else {
            Ok(restored)
        }
    }

    fn norm_key(p: &str) -> String {
        strip_extended_length_prefix(p)
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }

    fn filetime_ticks(ft: windows::Win32::Foundation::FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    /// When a Recycle Bin item was deleted. The Shell property is rounded to seconds, so
    /// prefer the record Windows keeps in the `$I` file next to the item's `$R` file.
    fn deleted_ticks(item: &IShellItem, item2: &IShellItem2) -> u64 {
        let from_record = || -> Option<u64> {
            let path = unsafe { take_pwstr(item.GetDisplayName(SIGDN_FILESYSPATH).ok()?) };
            let data = Path::new(&path);
            let id = data.file_name()?.to_str()?.strip_prefix("$R")?;
            let record = fs::read(data.with_file_name(format!("$I{id}"))).ok()?;
            Some(u64::from_le_bytes(record.get(16..24)?.try_into().ok()?))
        };
        from_record().unwrap_or_else(|| {
            unsafe { item2.GetFileTime(&PKEY_RECYCLE_DATE_DELETED) }
                .map(filetime_ticks)
                .unwrap_or(0)
        })
    }

    fn filetime_to_unix_secs(ft: windows::Win32::Foundation::FILETIME) -> i64 {
        let ticks = filetime_ticks(ft);
        if ticks == 0 {
            return 0;
        }
        (ticks / 10_000_000) as i64 - 11_644_473_600
    }

    /// Enumerates items currently inside the Windows Recycle Bin as `FileEntry` records.
    /// `type_label` holds the original folder location and `modified_secs` holds date deleted.
    pub fn enumerate_recycle_bin_entries() -> Result<Vec<FileEntry>, String> {
        let _com = ComScope::enter();
        let bin_item: IShellItem = unsafe {
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| format!("Cannot open Recycle Bin: {e}"))?
        };
        let enum_items: IEnumShellItems = unsafe {
            bin_item
                .BindToHandler(None, &BHID_EnumItems)
                .map_err(|e| format!("Cannot enumerate Recycle Bin: {e}"))?
        };

        let tz_off = local_utc_offset_secs();
        let mut out = Vec::new();
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            let hr = unsafe { enum_items.Next(&mut batch, Some(&mut fetched)) };
            if hr.is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else {
                continue;
            };
            let name = unsafe {
                match item
                    .GetDisplayName(SIGDN_PARENTRELATIVEEDITING)
                    .or_else(|_| item.GetDisplayName(SIGDN_NORMALDISPLAY))
                {
                    Ok(pw) => take_pwstr(pw),
                    Err(_) => continue,
                }
            };
            let path = unsafe {
                match item
                    .GetDisplayName(SIGDN_FILESYSPATH)
                    .or_else(|_| item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING))
                {
                    Ok(pw) => take_pwstr(pw),
                    Err(_) => continue,
                }
            };
            let is_dir = unsafe {
                item.GetAttributes(SFGAO_FOLDER)
                    .map(|a| (a.0 & SFGAO_FOLDER.0) != 0)
                    .unwrap_or(false)
            };
            let (orig_dir, deleted_secs, size) =
                if let Ok(item2) = windows::core::Interface::cast::<IShellItem2>(&item) {
                    let orig = unsafe {
                        item2
                            .GetString(&PKEY_RECYCLE_DELETED_FROM)
                            .map(|pw| take_pwstr(pw))
                            .unwrap_or_default()
                    };
                    let dt = unsafe {
                        item2
                            .GetFileTime(&PKEY_RECYCLE_DATE_DELETED)
                            .map(filetime_to_unix_secs)
                            .unwrap_or(0)
                    };
                    let sz = unsafe { item2.GetUInt64(&PKEY_SIZE).unwrap_or(0) };
                    (orig, dt, sz)
                } else {
                    (String::new(), 0, 0)
                };

            let modified_str = if deleted_secs > 0 {
                format_unix_timestamp(deleted_secs + tz_off)
            } else {
                String::new()
            };
            let extension = if is_dir {
                String::new()
            } else {
                Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default()
            };
            out.push(FileEntry {
                name_lower: name.to_lowercase(),
                name,
                path,
                is_dir,
                size,
                modified_secs: deleted_secs,
                modified_str,
                type_label: orig_dir,
                extension,
                is_hidden: false,
                found_in: None,
                cloud: None,
                taken: None,
            });
        }
        Ok(out)
    }

    fn item_fs_key(item: &IShellItem) -> Option<String> {
        let p = unsafe {
            item.GetDisplayName(SIGDN_FILESYSPATH)
                .or_else(|_| item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING))
                .ok()?
        };
        Some(norm_key(&unsafe { take_pwstr(p) }))
    }

    /// Applies a shell context-menu verb (`"undelete"` or `"delete"`) to Recycle Bin items matching `fs_paths`.
    fn apply_recycle_bin_verb_by_fs_paths(
        hwnd: HWND,
        fs_paths: &[String],
        verb: &[u8],
    ) -> Result<usize, String> {
        if fs_paths.is_empty() {
            return Ok(0);
        }
        let _com = ComScope::enter();
        let mut remaining: Vec<String> = fs_paths.iter().map(|p| norm_key(p)).collect();
        let bin_item: IShellItem = unsafe {
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| format!("Cannot open Recycle Bin: {e}"))?
        };
        let enum_items: IEnumShellItems = unsafe {
            bin_item
                .BindToHandler(None, &BHID_EnumItems)
                .map_err(|e| format!("Cannot enumerate Recycle Bin: {e}"))?
        };
        let mut done = 0usize;
        loop {
            if remaining.is_empty() {
                break;
            }
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            let hr = unsafe { enum_items.Next(&mut batch, Some(&mut fetched)) };
            if hr.is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else {
                continue;
            };
            let Some(key) = item_fs_key(&item) else {
                continue;
            };
            if let Some(pos) = remaining.iter().position(|w| *w == key) {
                if unsafe { invoke_shell_verb(hwnd, &item, verb) }.is_ok() {
                    done += 1;
                    remaining.remove(pos);
                }
            }
        }
        Ok(done)
    }

    pub fn restore_recycle_bin_by_fs_paths(
        hwnd: HWND,
        fs_paths: &[String],
    ) -> Result<usize, String> {
        let count = apply_recycle_bin_verb_by_fs_paths(hwnd, fs_paths, b"undelete\0")?;
        if count == 0 {
            Err("Could not restore selected item(s) from Recycle Bin".to_string())
        } else {
            Ok(count)
        }
    }

    pub fn delete_recycle_bin_by_fs_paths(
        hwnd: HWND,
        fs_paths: &[String],
    ) -> Result<usize, String> {
        let count = apply_recycle_bin_verb_by_fs_paths(hwnd, fs_paths, b"delete\0")?;
        if count == 0 {
            Err("Could not permanently delete selected item(s)".to_string())
        } else {
            Ok(count)
        }
    }

    pub fn restore_all_recycle_bin(hwnd: HWND) -> Result<usize, String> {
        let _com = ComScope::enter();
        let bin_item: IShellItem = unsafe {
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| format!("Cannot open Recycle Bin: {e}"))?
        };
        let enum_items: IEnumShellItems = unsafe {
            bin_item
                .BindToHandler(None, &BHID_EnumItems)
                .map_err(|e| format!("Cannot enumerate Recycle Bin: {e}"))?
        };
        let mut restored = 0usize;
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            let hr = unsafe { enum_items.Next(&mut batch, Some(&mut fetched)) };
            if hr.is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else {
                continue;
            };
            if unsafe { invoke_shell_verb(hwnd, &item, b"undelete\0") }.is_ok() {
                restored += 1;
            }
        }
        Ok(restored)
    }

    unsafe fn invoke_shell_verb(hwnd: HWND, item: &IShellItem, verb: &[u8]) -> Result<(), String> {
        let ctx: IContextMenu = item
            .BindToHandler(None, &BHID_SFUIObject)
            .map_err(|e| format!("BindToHandler(IContextMenu) failed: {e}"))?;
        let menu = CreatePopupMenu().map_err(|e| format!("CreatePopupMenu failed: {e}"))?;
        let res = (|| {
            ctx.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL)
                .map_err(|e| format!("QueryContextMenu failed: {e}"))?;
            let ici = CMINVOKECOMMANDINFO {
                cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                fMask: CMIC_MASK_FLAG_NO_UI,
                hwnd,
                lpVerb: PCSTR(verb.as_ptr()),
                lpParameters: PCSTR::null(),
                lpDirectory: PCSTR::null(),
                nShow: SW_SHOWNORMAL.0,
                dwHotKey: 0,
                hIcon: Default::default(),
            };
            ctx.InvokeCommand(&ici)
                .map_err(|e| format!("Shell verb InvokeCommand failed: {e}"))
        })();
        let _ = DestroyMenu(menu);
        res
    }

    unsafe fn invoke_undelete_verb(hwnd: HWND, item: &IShellItem) -> Result<(), String> {
        invoke_shell_verb(hwnd, item, b"undelete\0")
    }

    /// Executes an `UndoRecord`.
    pub fn execute_undo(hwnd: HWND, record: &UndoRecord) -> Result<Reversal, String> {
        match &record.action {
            UndoAction::Rename { old_path, new_path } => {
                let old_name = Path::new(old_path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| "Invalid original name".to_string())?;
                let restored = com_rename_item(hwnd, new_path, old_name)?;
                Ok(Reversal::whole(format!("Undid rename -> {old_name}"), Some(restored), record))
            }
            UndoAction::NewFolder { path } => {
                com_delete_paths(hwnd, std::slice::from_ref(path), false)?;
                Ok(Reversal::whole(
                    "Undid new folder (moved to Recycle Bin)".to_string(),
                    None,
                    record,
                ))
            }
            UndoAction::Copy { created_paths } => {
                let existing: Vec<String> = created_paths
                    .iter()
                    .filter(|p| Path::new(&maybe_extended_path(p)).exists())
                    .cloned()
                    .collect();
                if existing.is_empty() {
                    return Err("Copied files no longer exist".to_string());
                }
                let count = existing.len();
                com_delete_paths(hwnd, &existing, false)?;
                Ok(Reversal::whole(format!("Undid copy ({count} item(s) recycled)"), None, record))
            }
            UndoAction::Move { items } => {
                let reverse_pairs: Vec<(String, String)> = items
                    .iter()
                    .map(|(orig_src, moved_dst)| (moved_dst.clone(), orig_src.clone()))
                    .collect();
                let worked = move_back(hwnd, &reverse_pairs)?;
                let first = items.first().map(|(src, _)| src.clone());
                Ok(Reversal::split("Undid move", items, &worked, first, UndoRecord::moved))
            }
            UndoAction::RecycleDelete { original_paths } => {
                let worked = restore_from_recycle_bin(hwnd, original_paths)?;
                let first = original_paths.first().cloned();
                Ok(Reversal::split(
                    "Restored from Recycle Bin",
                    original_paths,
                    &worked,
                    first,
                    UndoRecord::recycle_delete,
                ))
            }
        }
    }

    /// Re-applies an `UndoRecord` that was previously undone.
    pub fn execute_redo(hwnd: HWND, record: &UndoRecord) -> Result<Reversal, String> {
        match &record.action {
            UndoAction::Rename { old_path, new_path } => {
                let new_name = Path::new(new_path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| "Invalid target name".to_string())?;
                let renamed = com_rename_item(hwnd, old_path, new_name)?;
                Ok(Reversal::whole(format!("Redid rename -> {new_name}"), Some(renamed), record))
            }
            UndoAction::NewFolder { path } => {
                fs::create_dir(maybe_extended_path(path))
                    .map_err(|e| format!("Redo new folder failed: {e}"))?;
                Ok(Reversal::whole("Redid new folder".to_string(), Some(path.clone()), record))
            }
            UndoAction::Copy { created_paths } => {
                let worked = restore_from_recycle_bin(hwnd, created_paths)?;
                let first = created_paths.first().cloned();
                Ok(Reversal::split("Redid copy", created_paths, &worked, first, UndoRecord::copy))
            }
            UndoAction::Move { items } => {
                let worked = move_back(hwnd, items)?;
                let first = items.first().map(|(_, dst)| dst.clone());
                Ok(Reversal::split("Redid move", items, &worked, first, UndoRecord::moved))
            }
            UndoAction::RecycleDelete { original_paths } => {
                let existing: Vec<String> = original_paths
                    .iter()
                    .filter(|p| Path::new(&maybe_extended_path(p)).exists())
                    .cloned()
                    .collect();
                if existing.is_empty() {
                    return Err("Item(s) to re-delete no longer exist".to_string());
                }
                let count = existing.len();
                com_delete_paths(hwnd, &existing, false)?;
                Ok(Reversal::whole(format!("Redid delete ({count} item(s) recycled)"), None, record))
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::Foundation::{E_ACCESSDENIED, S_OK};
        use windows::Win32::UI::Shell::{COPYENGINE_E_SHARING_VIOLATION_SRC, COPYENGINE_S_MERGE};

        #[test]
        fn only_finished_items_count_as_transferred() {
            assert!(was_transferred(S_OK));
            assert!(was_transferred(COPYENGINE_S_MERGE));
            assert!(!was_transferred(E_ACCESSDENIED));
            assert!(!was_transferred(COPYENGINE_S_USER_IGNORED));
            // Sent while the "Replace or Skip Files" window waits for an answer, and
            // never followed up for some items when the user closes it.
            assert!(!was_transferred(COPYENGINE_S_PENDING));
        }

        #[test]
        fn cancelling_is_not_described_as_a_failure() {
            assert_eq!(describe_failure(COPYENGINE_E_USER_CANCELLED), SKIPPED);
            assert!(describe_failure(E_ACCESSDENIED).starts_with("File operation failed"));
            // Windows has no text for this one, so the code itself must show.
            assert!(describe_failure(COPYENGINE_E_SHARING_VIOLATION_SRC).contains("0x8027"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_stack_pushes_pops_and_evicts_bounded_capacity() {
        let mut stack = UndoStack::new(3);
        assert!(stack.is_empty());
        assert_eq!(stack.pop(), None);

        stack.push(UndoRecord::new_folder(r"C:\Projects\New folder".into()));
        stack.push(UndoRecord::rename(
            r"C:\Projects\a.txt".into(),
            r"C:\Projects\b.txt".into(),
        ));
        stack.push(UndoRecord::copy(vec![r"C:\Projects\c.txt".into()]));
        assert_eq!(stack.len(), 3);
        assert_eq!(stack.peek_label(), Some("Copy 1 item(s)"));

        // Pushing 4th evicts oldest ("New folder")
        stack.push(UndoRecord::recycle_delete(vec![r"C:\Projects\d.txt".into()]));
        assert_eq!(stack.len(), 3);

        let top = stack.pop().unwrap();
        assert_eq!(
            top.action,
            UndoAction::RecycleDelete {
                original_paths: vec![r"C:\Projects\d.txt".into()]
            }
        );
        assert!(matches!(stack.pop().unwrap().action, UndoAction::Copy { .. }));
        assert!(matches!(
            stack.pop().unwrap().action,
            UndoAction::Rename { .. }
        ));
        assert!(stack.is_empty());
    }

    #[test]
    fn undo_stack_ignores_empty_noop_records() {
        let mut stack = UndoStack::default();
        stack.push(UndoRecord::copy(Vec::new()));
        stack.push(UndoRecord::moved(Vec::new()));
        stack.push(UndoRecord::recycle_delete(Vec::new()));
        stack.push(UndoRecord::rename(r"C:\a.txt".into(), r"C:\a.txt".into()));
        assert!(stack.is_empty());

        stack.push(UndoRecord::moved(vec![(
            r"C:\src\x.txt".into(),
            r"D:\dst\x.txt".into(),
        )]));
        assert_eq!(stack.len(), 1);
        stack.clear();
        assert!(stack.is_empty());
    }

    #[test]
    fn undo_stack_tracks_redo_and_clears_on_new_push() {
        let mut stack = UndoStack::new(2);
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());

        let r1 = UndoRecord::new_folder(r"C:\a".into());
        let r2 = UndoRecord::new_folder(r"C:\b".into());
        let r3 = UndoRecord::new_folder(r"C:\c".into());

        stack.push(r1.clone());
        stack.push(r2.clone());
        assert!(stack.can_undo());
        assert!(!stack.can_redo());

        let popped = stack.pop().unwrap();
        stack.push_redo(popped);
        assert!(stack.can_redo());
        assert_eq!(stack.redo_len(), 1);
        assert_eq!(stack.peek_redo_label(), Some(r2.label.as_str()));

        // Redoing keeps existing redo stack entries intact.
        let redone = stack.pop_redo().unwrap();
        stack.push_undo_keep_redo(redone);
        assert_eq!(stack.len(), 2);
        assert_eq!(stack.redo_len(), 0);

        // Push redo entries past capacity to verify bounded eviction.
        stack.push_redo(r1);
        stack.push_redo(r2);
        stack.push_redo(r3.clone());
        assert_eq!(stack.redo_len(), 2);
        assert_eq!(stack.peek_redo_label(), Some(r3.label.as_str()));

        // A new user operation clears redo history.
        stack.push(UndoRecord::rename(r"C:\x.txt".into(), r"C:\y.txt".into()));
        assert!(!stack.can_redo());
        assert_eq!(stack.redo_len(), 0);

        stack.push_redo(r3);
        stack.clear();
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());
    }
}
