use parking_lot::{Condvar, Mutex};
pub use rust_explorer::model::IconPixels;
use rust_explorer::cloud::{cloud_state, in_cloud_folder};
use rust_explorer::model::{
    format_ps_set_location_arg, format_unix_timestamp, format_wt_dir_arg, friendly_type_label,
    DriveInfo, FileEntry,
};
use rust_explorer::nav::{
    in_one_folder, is_wsl_root, maybe_extended_path, one_per_drive, strip_extended_length_prefix, wsl_root_prefix,
};
use rust_explorer::preview::win::{extract_shell_item_image, hbitmap_to_pbgra};
use rust_explorer::preview::BoundedLruCache;
use rust_explorer::thumbs::ThumbStore;
use rust_explorer::undo::win::{com_delete_paths, com_new_folder, com_rename_item};
use rust_explorer::undo::UndoRecord;
use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::mem::{size_of, transmute, zeroed};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::ptr::copy_nonoverlapping;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, OnceLock};
use std::time::UNIX_EPOCH;
use windows::core::{implement, Interface, GUID, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    BOOL, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, ERROR_NO_MORE_ITEMS,
    HANDLE, HGLOBAL, HWND, LPARAM, POINT, POINTL, S_FALSE, S_OK, WPARAM,
};
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetLogicalDrives, GetVolumeInformationW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, IDataObject, COINIT_APARTMENTTHREADED,
    DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::{
    COPYDATASTRUCT, CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{
    DoDragDrop, OleInitialize, OleUninitialize, RegisterDragDrop, ReleaseStgMedium,
    RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE,
    DROPEFFECT_NONE, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::SystemServices::{
    MK_CONTROL, MK_LBUTTON, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_SFUIObject, CFSTR_FILEDESCRIPTORW, IShellItem, SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists,
    DragQueryFileW, IShellFolder, SHBindToParent, SHCreateDataObject, SHGetFileInfoW, SHMultiFileProperties,
    SHParseDisplayName, ShellExecuteExW, ShellExecuteW, DROPFILES, HDROP, SEE_MASK_INVOKEIDLIST,
    SHELLEXECUTEINFOW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SMALLICON,
    SHGFI_USEFILEATTRIBUTES, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, DestroyIcon, GetIconInfo, GetWindowThreadProcessId, LoadIconW, LoadImageW,
    PostMessageW, HICON, ICONINFO, IDI_APPLICATION, IMAGE_ICON,
    LR_DEFAULTCOLOR, SW_SHOWNORMAL, SendMessageW, WM_APP, WM_COPYDATA,
};

const CF_UNICODETEXT_ID: u32 = 13;

pub const WM_EXPLORER_DROP: u32 = WM_APP + 10;
pub const WM_EXPLORER_DRAG_OVER: u32 = WM_APP + 11;
pub const WM_EXPLORER_DRAG_LEAVE: u32 = WM_APP + 12;
pub const WM_EXPLORER_ICON_READY: u32 = WM_APP + 13;
pub const WM_EXPLORER_OP_DONE: u32 = WM_APP + 14;

pub struct DropPayload {
    pub files: Vec<String>,
    pub screen_x: i32,
    pub screen_y: i32,
    pub ctrl_held: bool,
    pub shift_held: bool,
    /// Dragged with the right button: ask what to do.
    pub by_right: bool,
}

pub struct OpDonePayload {
    pub status_note: String,
    pub select_path: Option<String>,
    pub enter_rename: bool,
    pub undo_records: Vec<UndoRecord>,
    pub redo_records: Vec<UndoRecord>,
    pub undo_keep_redo: Vec<UndoRecord>,
}

pub fn load_embedded_icon(size: i32) -> HICON {
    unsafe {
        if let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) {
            if let Ok(h) = LoadImageW(
                hinst,
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            ) {
                if !h.0.is_null() {
                    return HICON(h.0);
                }
            }
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

pub use win_lite_core::win_util::{get_memory_usage_mb, to_wide, trim_working_set};

#[repr(C)]
struct TimeZoneInformation {
    bias: i32,
    standard_name: [u16; 32],
    standard_date: [u16; 8],
    standard_bias: i32,
    daylight_name: [u16; 32],
    daylight_date: [u16; 8],
    daylight_bias: i32,
}

type FnGetTimeZoneInformation = unsafe extern "system" fn(*mut TimeZoneInformation) -> u32;

static TZ_FN: OnceLock<Option<FnGetTimeZoneInformation>> = OnceLock::new();

pub fn local_utc_offset_secs() -> i64 {
    let fn_opt = *TZ_FN.get_or_init(|| unsafe {
        let k32_w = to_wide("kernel32.dll");
        let Ok(hmod) = GetModuleHandleW(PCWSTR(k32_w.as_ptr())) else {
            return None;
        };
        GetProcAddress(hmod, PCSTR(b"GetTimeZoneInformation\0".as_ptr()))
            .map(|f| transmute::<_, FnGetTimeZoneInformation>(f))
    });
    let Some(get_tz) = fn_opt else {
        return 0;
    };
    unsafe {
        let mut tzi: TimeZoneInformation = zeroed();
        let mode = get_tz(&mut tzi);
        if mode == u32::MAX {
            return 0;
        }
        let extra = match mode {
            1 => tzi.standard_bias,
            2 => tzi.daylight_bias,
            _ => 0,
        };
        -((tzi.bias + extra) as i64) * 60
    }
}

/// Enumerates mounted Windows logical drives with volume labels and free/total byte counts.
pub fn enumerate_drives() -> Vec<DriveInfo> {
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for bit in 0..26u32 {
        if (mask & (1 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root = format!("{letter}:\\");
        let root_w = to_wide(&root);

        let mut vol_buf = [0u16; 128];
        let mut label_name = String::new();
        unsafe {
            if GetVolumeInformationW(
                PCWSTR(root_w.as_ptr()),
                Some(&mut vol_buf),
                None,
                None,
                None,
                None,
            )
            .is_ok()
            {
                let nul = vol_buf.iter().position(|&c| c == 0).unwrap_or(vol_buf.len());
                label_name = String::from_utf16_lossy(&vol_buf[..nul]);
            }
        }

        let mut free_bytes = 0u64;
        let mut total_bytes = 0u64;
        unsafe {
            let _ = GetDiskFreeSpaceExW(
                PCWSTR(root_w.as_ptr()),
                Some(&mut free_bytes),
                Some(&mut total_bytes),
                None,
            );
        }

        let label = if label_name.trim().is_empty() {
            format!("Local Disk ({letter}:)")
        } else {
            format!("{label_name} ({letter}:)")
        };

        out.push(DriveInfo {
            root,
            label,
            free_bytes,
            total_bytes,
        });
    }
    out
}

/// Enumerates installed WSL distributions from `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`.
pub fn enumerate_wsl_distros() -> Vec<String> {
    unsafe {
        let subkey_w = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Lxss");
        let mut root_key: HKEY = zeroed();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE,
            &mut root_key,
        )
        .is_err()
        {
            return Vec::new();
        }

        let read_reg_sz = |hkey: HKEY, name: &str| -> Option<String> {
            let val_w = to_wide(name);
            let mut reg_type = REG_VALUE_TYPE(0);
            let mut buf = [0u16; 260];
            let mut bytes = (buf.len() * size_of::<u16>()) as u32;
            if RegQueryValueExW(
                hkey,
                PCWSTR(val_w.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut bytes),
            )
            .is_ok()
                && reg_type == REG_SZ
            {
                let u16_len = (bytes as usize / 2).min(buf.len());
                let end = buf[..u16_len]
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(u16_len);
                let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
            None
        };

        let default_guid = read_reg_sz(root_key, "DefaultDistribution");
        let mut entries: Vec<(bool, String)> = Vec::new();
        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 260];
            let mut name_len = name_buf.len() as u32;
            let res = RegEnumKeyExW(
                root_key,
                idx,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                PWSTR::null(),
                None,
                None,
            );
            idx += 1;
            if res.is_err() {
                if res == ERROR_NO_MORE_ITEMS.into() {
                    break;
                }
                break;
            }
            let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let sub_w = to_wide(&sub_name);
            let mut child_key: HKEY = zeroed();
            if RegOpenKeyExW(
                root_key,
                PCWSTR(sub_w.as_ptr()),
                0,
                KEY_QUERY_VALUE,
                &mut child_key,
            )
            .is_ok()
            {
                if let Some(distro) = read_reg_sz(child_key, "DistributionName") {
                    let is_default = default_guid
                        .as_deref()
                        .is_some_and(|g| g.eq_ignore_ascii_case(&sub_name));
                    entries.push((is_default, distro));
                }
                let _ = RegCloseKey(child_key);
            }
        }
        let _ = RegCloseKey(root_key);

        entries.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
        });
        let mut out = Vec::with_capacity(entries.len());
        for (_, d) in entries {
            if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&d)) {
                out.push(d);
            }
        }
        out
    }
}

/// Reads directory entries using Win32 metadata (fast, low memory, supports WSL & `\\?\` long paths).
pub fn read_dir_entries(path: &str, show_hidden: bool) -> Result<Vec<FileEntry>, String> {
    if is_wsl_root(path) {
        let distros = enumerate_wsl_distros();
        if distros.is_empty() {
            return Err("No WSL distributions found".to_string());
        }
        let prefix = wsl_root_prefix(path);
        return Ok(distros
            .into_iter()
            .map(|name| FileEntry {
                name_lower: name.to_lowercase(),
                path: format!("{prefix}\\{name}"),
                name,
                is_dir: true,
                size: 0,
                modified_secs: 0,
                modified_str: String::new(),
                type_label: "WSL Distribution".to_string(),
                extension: String::new(),
                is_hidden: false,
                found_in: None,
                cloud: None,
                taken: None,
            })
            .collect());
    }

    let tz_offset = local_utc_offset_secs();
    let open_path = maybe_extended_path(path);
    let rd = fs::read_dir(&open_path).map_err(|e| format!("Cannot open {path}: {e}"))?;
    let in_cloud = in_cloud_folder(path);
    let mut out = Vec::new();

    for item in rd.flatten() {
        out.extend(file_entry(&item, show_hidden, tz_offset, in_cloud));
    }
    Ok(out)
}

/// `None` if the item cannot be read, or is hidden and `show_hidden` is off.
pub fn file_entry(
    item: &fs::DirEntry,
    show_hidden: bool,
    tz_offset: i64,
    in_cloud: bool,
) -> Option<FileEntry> {
    let name = item.file_name().to_string_lossy().to_string();
    let full_path = strip_extended_length_prefix(&item.path().to_string_lossy());
    let ext_child = maybe_extended_path(&full_path);
    let meta = item.metadata().or_else(|_| fs::symlink_metadata(&ext_child)).ok()?;

    let attrs = meta.file_attributes();
    let is_hidden = (attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0 || name.starts_with('.');
    if !show_hidden && is_hidden {
        return None;
    }

    let is_dir = meta.is_dir()
        || (meta.file_type().is_symlink() && fs::metadata(&ext_child).is_ok_and(|m| m.is_dir()));
    let size = if is_dir { 0 } else { meta.len() };
    let modified_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let modified_str = if modified_secs > 0 {
        format_unix_timestamp(modified_secs + tz_offset)
    } else {
        String::new()
    };

    let extension = if is_dir {
        String::new()
    } else {
        Path::new(&name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default()
    };
    let type_label = friendly_type_label(is_dir, &extension);

    Some(FileEntry {
        name_lower: name.to_lowercase(),
        name,
        path: full_path,
        is_dir,
        size,
        modified_secs,
        modified_str,
        type_label,
        extension,
        is_hidden,
        found_in: None,
        cloud: if in_cloud { cloud_state(attrs, is_dir) } else { None },
        taken: None,
    })
}

/// Returns `true` only for file extensions that carry unique per-file shell thumbnails/icons.
/// All other files (source code, text, archives, etc.) and folders share a single cached icon per
/// extension/size to avoid redundant `IShellItemImageFactory` allocations and WIC codec overhead.
pub fn should_use_per_file_thumbnail(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "bmp"
            | "gif"
            | "ico"
            | "tif"
            | "tiff"
            | "heic"
            | "heif"
            | "avif"
            | "svg"
            | "psd"
            | "raw"
            | "cr2"
            | "nef"
            | "arw"
            | "dng"
            | "mp4"
            | "mkv"
            | "mov"
            | "avi"
            | "wmv"
            | "webm"
            | "m4v"
            | "flv"
            | "ts"
            | "pdf"
            | "exe"
            | "lnk"
            | "url"
            | "appx"
            | "msix"
    )
}

enum IconJob {
    DirFolder,
    Computer,
    Entry {
        path: String,
        ext: String,
        is_dir: bool,
    },
    Drive(String),
    SidebarPath(String),
}

struct IconRequest {
    key: String,
    size: i32,
    job: IconJob,
}

struct IconMap {
    icons: BoundedLruCache<String, Option<Arc<IconPixels>>>,
    pending: HashSet<String>,
}

/// Cloud photos fetch each thumbnail from the network, about a second apiece. Measured on an
/// iCloud folder, 4 to 8 at once load five times faster than one; more than that gains nothing.
const THUMB_WORKERS: usize = 6;

struct ThumbJob {
    path: String,
    ext: String,
    size: i32,
}

impl ThumbJob {
    fn new(entry: &FileEntry, size: i32) -> Self {
        Self {
            path: entry.path.clone(),
            ext: entry.extension.clone(),
            size,
        }
    }
}

fn thumb_key(entry: &FileEntry, size: i32) -> String {
    format!("thumb:{}@{size}", entry.path.to_ascii_lowercase())
}

struct ThumbLoader {
    store: Mutex<ThumbStore<ThumbJob, Option<Arc<IconPixels>>>>,
    queued: Condvar,
}

fn load_thumbnail(job: &ThumbJob) -> Option<IconPixels> {
    let extract =
        || extract_shell_item_image(&job.path, job.size, SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK);
    // Cloud providers fail now and then when busy, and a second try works.
    extract().or_else(extract).or_else(|| {
        extract_shfi_pixels(&format!("file.{}", job.ext), FILE_ATTRIBUTE_NORMAL.0, true, true)
    })
}

/// Non-blocking icon & thumbnail cache. COM STA worker threads extract premultiplied BGRA
/// bitmaps so Direct2D `WM_PAINT` never blocks on shell icon I/O: one for icons, several for
/// thumbnails, which can be slow enough to hold up everything behind them.
pub struct AsyncIconStore {
    map: Arc<Mutex<IconMap>>,
    tx: Sender<IconRequest>,
    thumbs: Arc<ThumbLoader>,
    thumb_workers_started: AtomicBool,
    notify: (isize, u32),
}

impl AsyncIconStore {
    pub fn new(notify_hwnd: HWND, notify_msg: u32) -> Self {
        let map = Arc::new(Mutex::new(IconMap {
            icons: BoundedLruCache::new(128),
            pending: HashSet::new(),
        }));
        let (tx, rx) = mpsc::channel::<IconRequest>();
        let worker_map = Arc::clone(&map);
        let hwnd_raw = notify_hwnd.0 as isize;
        let pending_repaint = Arc::new(AtomicBool::new(false));
        let worker_repaint = Arc::clone(&pending_repaint);

        std::thread::spawn(move || {
            let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() };
            while let Ok(req) = rx.recv() {
                let mut batch = vec![req];
                while batch.len() < 24 {
                    match rx.try_recv() {
                        Ok(more) => batch.push(more),
                        Err(_) => break,
                    }
                }

                for item in batch {
                    let pixels = match &item.job {
                        IconJob::DirFolder => {
                            if item.size > 32 {
                                extract_via_shell_item("C:\\Windows", item.size).or_else(|| {
                                    extract_shfi_pixels(
                                        "folder",
                                        FILE_ATTRIBUTE_DIRECTORY.0,
                                        true,
                                        true,
                                    )
                                })
                            } else {
                                extract_shfi_pixels(
                                    "folder",
                                    FILE_ATTRIBUTE_DIRECTORY.0,
                                    true,
                                    item.size >= 28,
                                )
                            }
                        }
                        // This PC itself. Its icon file would give the icon of .dll files.
                        IconJob::Computer => extract_via_shell_item(
                            "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                            item.size,
                        ),
                        IconJob::Entry { path, ext, is_dir } => {
                            if *is_dir {
                                if item.size > 32 {
                                    extract_via_shell_item("C:\\Windows", item.size).or_else(|| {
                                        extract_shfi_pixels(
                                            "folder",
                                            FILE_ATTRIBUTE_DIRECTORY.0,
                                            true,
                                            true,
                                        )
                                    })
                                } else {
                                    extract_shfi_pixels(
                                        "folder",
                                        FILE_ATTRIBUTE_DIRECTORY.0,
                                        true,
                                        item.size >= 28,
                                    )
                                }
                            } else if !path.is_empty() && item.size > 32 {
                                extract_via_shell_item(path, item.size).or_else(|| {
                                    let dummy = if ext.is_empty() {
                                        "file".to_string()
                                    } else {
                                        format!("file.{ext}")
                                    };
                                    extract_shfi_pixels(&dummy, FILE_ATTRIBUTE_NORMAL.0, true, true)
                                })
                            } else if !path.is_empty()
                                && matches!(ext.as_str(), "exe" | "lnk" | "ico" | "url")
                            {
                                extract_via_shell_item(path, item.size).or_else(|| {
                                    extract_shfi_pixels(
                                        path,
                                        FILE_ATTRIBUTE_NORMAL.0,
                                        false,
                                        item.size >= 28,
                                    )
                                })
                            } else {
                                let dummy = if ext.is_empty() {
                                    "file".to_string()
                                } else {
                                    format!("file.{ext}")
                                };
                                extract_shfi_pixels(
                                    &dummy,
                                    FILE_ATTRIBUTE_NORMAL.0,
                                    true,
                                    item.size >= 28,
                                )
                            }
                        }
                        IconJob::Drive(root) => extract_shfi_pixels(
                            root,
                            FILE_ATTRIBUTE_DIRECTORY.0,
                            false,
                            item.size >= 28,
                        ),
                        IconJob::SidebarPath(path) => extract_via_shell_item(path, item.size)
                            .or_else(|| {
                                extract_shfi_pixels(
                                    path,
                                    FILE_ATTRIBUTE_DIRECTORY.0,
                                    false,
                                    item.size >= 28,
                                )
                            })
                            .or_else(|| {
                                extract_shfi_pixels(
                                    "folder",
                                    FILE_ATTRIBUTE_DIRECTORY.0,
                                    true,
                                    item.size >= 28,
                                )
                            }),
                    }
                    .map(Arc::new);

                    let mut g = worker_map.lock();
                    g.pending.remove(&item.key);
                    g.icons.insert(item.key, pixels);
                }

                if !worker_repaint.swap(true, Ordering::SeqCst) {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            notify_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                    worker_repaint.store(false, Ordering::SeqCst);
                }
            }
            if com_ok {
                unsafe { CoUninitialize() };
            }
        });

        Self {
            map,
            tx,
            thumbs: Arc::new(ThumbLoader {
                store: Mutex::new(ThumbStore::new(64)),
                queued: Condvar::new(),
            }),
            thumb_workers_started: AtomicBool::new(false),
            notify: (hwnd_raw, notify_msg),
        }
    }

    fn start_thumb_workers(&self) {
        let (hwnd_raw, notify_msg) = self.notify;
        for _ in 0..THUMB_WORKERS {
            let loader = Arc::clone(&self.thumbs);
            std::thread::spawn(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                loop {
                    let (key, job) = {
                        let mut store = loader.store.lock();
                        loop {
                            match store.next_job() {
                                Some(next) => break next,
                                None => loader.queued.wait(&mut store),
                            }
                        }
                    };
                    let pixels = load_thumbnail(&job).map(Arc::new);
                    loader.store.lock().finish(key, pixels);
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            notify_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            });
        }
    }

    /// Call before a paint asks for thumbnails, and `end_frame` after.
    pub fn begin_frame(&self) {
        self.thumbs.store.lock().begin_frame();
    }

    /// Starts loading what the paint asked for. Returns how many thumbnails the cache holds.
    pub fn end_frame(&self) -> usize {
        let (capacity, has_jobs) = {
            let mut store = self.thumbs.store.lock();
            store.end_frame();
            (store.capacity(), store.has_jobs())
        };
        if has_jobs {
            if !self.thumb_workers_started.swap(true, Ordering::SeqCst) {
                self.start_thumb_workers();
            }
            self.thumbs.queued.notify_all();
        }
        capacity
    }

    fn get_or_send(&self, key: String, size: i32, job: IconJob) -> Option<(String, Arc<IconPixels>)> {
        let mut g = self.map.lock();
        if let Some(cached) = g.icons.get(&key) {
            return cached.as_ref().map(|px| (key, Arc::clone(px)));
        }
        if g.pending.insert(key.clone()) {
            let _ = self.tx.send(IconRequest { key, size, job });
        }
        None
    }

    pub fn get_or_queue_entry(&self, entry: &FileEntry, size: i32) -> Option<(String, Arc<IconPixels>)> {
        let is_unc = entry.path.starts_with("\\\\");
        let key = if entry.is_dir {
            format!("__DIR__@{size}")
        } else if !is_unc && matches!(entry.extension.as_str(), "exe" | "lnk" | "ico" | "url") {
            format!("path:{}@{size}", entry.path.to_ascii_lowercase())
        } else {
            format!("ext:{}@{size}", entry.extension)
        };
        let job = if entry.is_dir {
            IconJob::DirFolder
        } else {
            IconJob::Entry {
                path: if is_unc { String::new() } else { entry.path.clone() },
                ext: entry.extension.clone(),
                is_dir: false,
            }
        };
        self.get_or_send(key, size, job)
    }

    pub fn get_or_queue_thumbnail(
        &self,
        entry: &FileEntry,
        size: i32,
    ) -> Option<(String, Arc<IconPixels>)> {
        if entry.path.starts_with("\\\\") {
            return self.get_or_queue_entry(entry, size.min(48));
        }
        if entry.is_dir {
            return self.get_or_queue_folder(size);
        }
        if !should_use_per_file_thumbnail(&entry.extension) {
            if size <= 32 {
                return self.get_or_queue_entry(entry, size);
            }
            let key = format!("ext:{}@{size}", entry.extension);
            let job = IconJob::Entry {
                path: entry.path.clone(),
                ext: entry.extension.clone(),
                is_dir: false,
            };
            return self.get_or_send(key, size, job);
        }
        let key = thumb_key(entry, size);
        let pixels = self
            .thumbs
            .store
            .lock()
            .get_or_queue(&key, || ThumbJob::new(entry, size))
            .cloned()
            .flatten()?;
        Some((key, pixels))
    }

    /// Loads a thumbnail that is about to scroll into view, once nothing visible is waiting.
    pub fn prefetch_thumbnail(&self, entry: &FileEntry, size: i32) {
        if entry.is_dir
            || entry.path.starts_with("\\\\")
            || !should_use_per_file_thumbnail(&entry.extension)
        {
            return;
        }
        let mut store = self.thumbs.store.lock();
        store.prefetch(&thumb_key(entry, size), || ThumbJob::new(entry, size));
    }

    pub fn get_or_queue_drive(&self, root: &str, size: i32) -> Option<(String, Arc<IconPixels>)> {
        let key = format!("drv:{}@{size}", root.to_ascii_lowercase());
        self.get_or_send(key, size, IconJob::Drive(root.to_string()))
    }

    pub fn get_or_queue_folder(&self, size: i32) -> Option<(String, Arc<IconPixels>)> {
        self.get_or_send(format!("__DIR__@{size}"), size, IconJob::DirFolder)
    }

    pub fn get_or_queue_path(&self, path: &str, size: i32) -> Option<(String, Arc<IconPixels>)> {
        if path == "__THIS_PC__" {
            return self.get_or_send(format!("__THIS_PC__@{size}"), size, IconJob::Computer);
        }
        if path.starts_with("\\\\") {
            return self.get_or_queue_folder(size);
        }
        let key = format!("spath:{}@{size}", path.to_ascii_lowercase());
        self.get_or_send(key, size, IconJob::SidebarPath(path.to_string()))
    }

    pub fn evict_thumbnails(&self) {
        self.thumbs.store.lock().clear();
    }

    pub fn clear(&self) {
        let mut g = self.map.lock();
        g.icons.clear();
        g.pending.clear();
        self.thumbs.store.lock().clear();
    }
}

fn extract_via_shell_item(path: &str, size: i32) -> Option<IconPixels> {
    extract_shell_item_image(path, size, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
}

fn extract_shfi_pixels(target: &str, attr: u32, use_attrs: bool, large: bool) -> Option<IconPixels> {
    let mut shfi = SHFILEINFOW::default();
    let mut flags = SHGFI_ICON | if large { SHGFI_LARGEICON } else { SHGFI_SMALLICON };
    if use_attrs {
        flags |= SHGFI_USEFILEATTRIBUTES;
    }
    let wide = to_wide(target);
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(attr),
            Some(&mut shfi),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    let hicon = shfi.hIcon;
    if res != 0 && !hicon.is_invalid() {
        let px = unsafe { hicon_to_pbgra(hicon) };
        unsafe {
            let _ = DestroyIcon(hicon);
        }
        return px;
    }
    if !use_attrs {
        return extract_shfi_pixels("file", FILE_ATTRIBUTE_NORMAL.0, true, large);
    }
    None
}

unsafe fn hicon_to_pbgra(hicon: HICON) -> Option<IconPixels> {
    let mut ii = ICONINFO::default();
    if GetIconInfo(hicon, &mut ii).is_err() {
        return None;
    }
    let res = if !ii.hbmColor.is_invalid() {
        hbitmap_to_pbgra(ii.hbmColor)
    } else if !ii.hbmMask.is_invalid() {
        hbitmap_to_pbgra(ii.hbmMask)
    } else {
        None
    };
    if !ii.hbmColor.is_invalid() {
        let _ = DeleteObject(ii.hbmColor);
    }
    if !ii.hbmMask.is_invalid() {
        let _ = DeleteObject(ii.hbmMask);
    }
    res
}

/// Reads UTF-16 text (`CF_UNICODETEXT`) from the Windows clipboard.
pub fn read_text_from_clipboard(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return None;
        }
        let mut out = None;
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT_ID) {
            if !handle.is_invalid() {
                let hglobal = HGLOBAL(handle.0);
                let ptr = GlobalLock(hglobal) as *const u16;
                if !ptr.is_null() {
                    let mut len = 0usize;
                    while len < 65_536 && *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    out = Some(String::from_utf16_lossy(slice));
                    let _ = GlobalUnlock(hglobal);
                }
            }
        }
        let _ = CloseClipboard();
        out
    }
}

/// Copies UTF-16 text to the clipboard.
pub fn copy_text_to_clipboard(hwnd: HWND, text: &str) {
    let wide = to_wide(text);
    let byte_len = wide.len() * size_of::<u16>();
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(hmem);
                let _ = SetClipboardData(CF_UNICODETEXT_ID, HANDLE(hmem.0));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Writes `CF_HDROP` + `Preferred DropEffect` to the Windows clipboard for Cut/Copy compatibility.
pub fn clipboard_set_files(hwnd: HWND, paths: &[String], is_cut: bool) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut wide_list: Vec<u16> = Vec::new();
    for p in paths {
        wide_list.extend(p.encode_utf16());
        wide_list.push(0);
    }
    wide_list.push(0); // double null terminator

    let header_bytes = size_of::<DROPFILES>();
    let total_bytes = header_bytes + wide_list.len() * size_of::<u16>();

    unsafe {
        OpenClipboard(hwnd).map_err(|e| format!("OpenClipboard failed: {e}"))?;
        let _ = EmptyClipboard();

        let hdrop_mem = GlobalAlloc(GMEM_MOVEABLE, total_bytes)
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let ptr = GlobalLock(hdrop_mem) as *mut u8;
        if !ptr.is_null() {
            let df = DROPFILES {
                pFiles: header_bytes as u32,
                pt: POINT { x: 0, y: 0 },
                fNC: BOOL(0),
                fWide: BOOL(1),
            };
            std::ptr::write(ptr as *mut DROPFILES, df);
            let dst = ptr.add(header_bytes) as *mut u16;
            copy_nonoverlapping(wide_list.as_ptr(), dst, wide_list.len());
            let _ = GlobalUnlock(hdrop_mem);
            let _ = SetClipboardData(CF_HDROP.0 as u32, HANDLE(hdrop_mem.0));
        }

        let pref_name = to_wide("Preferred DropEffect");
        let fmt_pref = RegisterClipboardFormatW(PCWSTR(pref_name.as_ptr()));
        if fmt_pref != 0 {
            if let Ok(hpref) = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>()) {
                let p_eff = GlobalLock(hpref) as *mut u32;
                if !p_eff.is_null() {
                    *p_eff = if is_cut {
                        DROPEFFECT_MOVE.0
                    } else {
                        DROPEFFECT_COPY.0
                    };
                    let _ = GlobalUnlock(hpref);
                    let _ = SetClipboardData(fmt_pref, HANDLE(hpref.0));
                }
            }
        }

        let _ = CloseClipboard();
    }
    Ok(())
}

/// Lock-free check for whether the clipboard currently holds file drop data (`CF_HDROP`).
pub fn clipboard_has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() }
}

/// Empties the Windows Recycle Bin using the standard confirmation UI.
/// Returns `Ok(true)` if emptied, `Ok(false)` if already empty or cancelled.
pub fn empty_recycle_bin(hwnd: HWND) -> Result<bool, String> {
    use windows::Win32::Foundation::E_UNEXPECTED;
    use windows::Win32::UI::Shell::SHEmptyRecycleBinW;
    let hr = unsafe { SHEmptyRecycleBinW(hwnd, PCWSTR::null(), 0) };
    match hr {
        Ok(()) => Ok(true),
        Err(e) if e.code() == E_UNEXPECTED => Ok(false),
        Err(e) => Err(format!("Empty Recycle Bin failed: {e}")),
    }
}

/// Reads `CF_HDROP` + `Preferred DropEffect` from the Windows clipboard.
pub fn clipboard_get_files(hwnd: HWND) -> Option<(Vec<String>, bool)> {
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return None;
        }

        let mut files = Vec::new();
        if let Ok(handle) = GetClipboardData(CF_HDROP.0 as u32) {
            if !handle.is_invalid() {
                let hdrop = HDROP(handle.0);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for idx in 0..count {
                    let needed = DragQueryFileW(hdrop, idx, None);
                    if needed > 0 {
                        let mut buf = vec![0u16; (needed + 1) as usize];
                        let written = DragQueryFileW(hdrop, idx, Some(&mut buf));
                        if written > 0 {
                            files.push(String::from_utf16_lossy(&buf[..written as usize]));
                        }
                    }
                }
            }
        }

        let mut is_move = false;
        let pref_name = to_wide("Preferred DropEffect");
        let fmt_pref = RegisterClipboardFormatW(PCWSTR(pref_name.as_ptr()));
        if fmt_pref != 0 {
            if let Ok(handle) = GetClipboardData(fmt_pref) {
                if !handle.is_invalid() {
                    let hglobal = HGLOBAL(handle.0);
                    let ptr = GlobalLock(hglobal) as *const u32;
                    if !ptr.is_null() {
                        is_move = (*ptr & DROPEFFECT_MOVE.0) != 0;
                        let _ = GlobalUnlock(hglobal);
                    }
                }
            }
        }

        let _ = CloseClipboard();
        if files.is_empty() {
            None
        } else {
            Some((files, is_move))
        }
    }
}

/// Deletes files to the Windows Recycle Bin (or permanently if `permanent` is true) via COM `IFileOperation`.
pub fn delete_paths(hwnd: HWND, paths: &[String], permanent: bool) -> Result<(), String> {
    com_delete_paths(hwnd, paths, permanent)
}

pub fn create_new_folder(hwnd: HWND, dir: &str) -> Result<String, String> {
    com_new_folder(hwnd, dir)
}

pub fn rename_entry(hwnd: HWND, old_path: &str, new_name: &str) -> Result<String, String> {
    com_rename_item(hwnd, old_path, new_name)
}

pub fn shell_open_async(file: String, params: Option<String>) {
    std::thread::spawn(move || {
        shell_open(HWND::default(), &file, params.as_deref());
    });
}

pub fn shell_open(hwnd: HWND, file: &str, params: Option<&str>) {
    let verb_w = to_wide("open");
    let file_w = to_wide(file);
    let params_w = params.map(to_wide);
    let params_ptr = params_w
        .as_ref()
        .map(|v| PCWSTR(v.as_ptr()))
        .unwrap_or(PCWSTR::null());

    unsafe {
        ShellExecuteW(
            hwnd,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(file_w.as_ptr()),
            params_ptr,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn open_properties_async(hwnd: HWND, path: String) {
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        open_properties(HWND(hwnd_raw as *mut _), &path);
    });
}

/// Shows one Properties window for all the files.
pub fn show_properties(hwnd: HWND, mut paths: Vec<String>) {
    if paths.len() == 1 {
        open_properties_async(hwnd, paths.remove(0));
    } else if let Some(files) = files_data_object(&paths) {
        let _ = unsafe { SHMultiFileProperties(&files, 0) };
    }
}

fn open_properties(hwnd: HWND, path: &str) {
    let verb_w = to_wide("properties");
    let file_w = to_wide(path);
    let mut sei: SHELLEXECUTEINFOW = unsafe { zeroed() };
    sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_INVOKEIDLIST;
    sei.hwnd = hwnd;
    sei.lpVerb = PCWSTR(verb_w.as_ptr());
    sei.lpFile = PCWSTR(file_w.as_ptr());
    sei.nShow = SW_SHOWNORMAL.0;
    unsafe {
        let _ = ShellExecuteExW(&mut sei);
    }
}

/// Hands a path to an open window. False if that window was not ready.
pub fn send_path(window: HWND, kind: usize, path: &str) -> bool {
    let data = COPYDATASTRUCT {
        dwData: kind,
        cbData: path.len() as u32,
        lpData: path.as_ptr() as *mut _,
    };
    unsafe {
        // Only the program the user just used may pass on the focus.
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let data = LPARAM(&data as *const _ as isize);
        SendMessageW(window, WM_COPYDATA, WPARAM(0), data).0 != 0
    }
}

/// Opens a new window with its tabs under `at`, on This PC if there is no folder. It takes over
/// `moved_tab`, which is text from `moved_tab::to_text`.
pub fn open_new_window(folder: Option<&str>, at: POINT, moved_tab: Option<String>) -> std::io::Result<()> {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command.args(["--new-window", "--no-session", "--at", &format!("{},{}", at.x, at.y)]);
    let Some(moved_tab) = moved_tab else {
        return command.args(folder).spawn().map(drop);
    };
    // A long selection does not fit on a command line.
    command.arg("--moved-tab").args(folder).stdin(std::process::Stdio::piped());
    let input = command.spawn()?.stdin.take();
    std::thread::spawn(move || {
        use std::io::Write;
        input.map(|mut input| input.write_all(moved_tab.as_bytes()))
    });
    Ok(())
}

pub fn open_terminal_async(dir: String) {
    std::thread::spawn(move || {
        open_terminal(HWND::default(), &dir);
    });
}

pub fn open_terminal(hwnd: HWND, dir: &str) {
    let wt_path = std::env::var("LOCALAPPDATA")
        .map(|l| PathBuf::from(l).join("Microsoft\\WindowsApps\\wt.exe"))
        .ok();
    if wt_path.as_ref().map(|p| p.exists()).unwrap_or(false) {
        let args = format_wt_dir_arg(dir);
        shell_open(hwnd, "wt.exe", Some(&args));
    } else {
        let args = format_ps_set_location_arg(dir);
        shell_open(hwnd, "powershell.exe", Some(&args));
    }
}

/// Resolves user Quick Access directories (`Desktop`, `Downloads`, `Documents`, `Pictures`, `Videos`, `Music`).
pub fn quick_access_dirs() -> Vec<(String, String)> {
    let mut items = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(profile);
        for name in ["Desktop", "Downloads", "Documents", "Pictures", "Videos", "Music"] {
            let p = base.join(name);
            if p.is_dir() {
                items.push((name.to_string(), p.to_string_lossy().to_string()));
            }
        }
    }
    items
}

/// Initializes OLE on the UI thread for `RegisterDragDrop` and `DoDragDrop`.
pub fn init_ole() -> bool {
    unsafe {
        if OleInitialize(None).is_ok() {
            return true;
        }
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        false
    }
}

pub fn uninit_ole() {
    unsafe {
        OleUninitialize();
    }
}

struct OwnedPidlList(Vec<*mut ITEMIDLIST>);

impl Drop for OwnedPidlList {
    fn drop(&mut self) {
        for pidl in self.0.drain(..) {
            if !pidl.is_null() {
                unsafe {
                    CoTaskMemFree(Some(pidl as *const _));
                }
            }
        }
    }
}

/// Tells what a drop at a screen point would do: sources, Ctrl held, Shift held.
pub type DropEffectAt = fn(HWND, POINT, &[String], bool, bool) -> DROPEFFECT;
/// The folder that a drop at a screen point goes to.
pub type FolderAt = fn(HWND, POINT) -> Option<String>;

#[implement(IDropTarget)]
struct ExplorerDropTarget {
    hwnd: HWND,
    effect_at: DropEffectAt,
    folder_at: FolderAt,
    dragged: RefCell<Option<Dragged>>,
}

/// What is over the window.
struct Dragged {
    /// One path per drive. Empty for files that have no path yet, such as mail attachments.
    paths: Vec<String>,
    by_right: bool,
}

/// Whether the source would write new files, for example from a mail or a ZIP archive.
fn offers_new_files(obj: &IDataObject) -> bool {
    let format = unsafe { RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW) };
    unsafe { obj.QueryGetData(&global_format(format as u16)) == S_OK }
}

/// Lets Windows save the dropped files, because only it knows how to read them.
fn drop_on_folder(
    folder: &str,
    obj: &IDataObject,
    dragged: &Dragged,
    keys: MODIFIERKEYS_FLAGS,
    pt: POINTL,
    allowed: DROPEFFECT,
) -> windows::core::Result<DROPEFFECT> {
    let folder = to_wide(&strip_extended_length_prefix(folder));
    let button = if dragged.by_right { MK_RBUTTON } else { MK_LBUTTON };
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(PCWSTR(folder.as_ptr()), None)?;
        let target: IDropTarget = folder.BindToHandler(None, &BHID_SFUIObject)?;
        let mut effect = allowed;
        target.DragEnter(obj, keys | button, pt, &mut effect)?;
        effect = allowed;
        target.Drop(obj, keys, pt, &mut effect)?;
        Ok(effect)
    }
}

fn hdrop_format_etc() -> FORMATETC {
    global_format(CF_HDROP.0)
}

fn global_format(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn dragged_files(obj: &IDataObject) -> Vec<String> {
    let mut files = Vec::new();
    unsafe {
        if let Ok(mut medium) = obj.GetData(&hdrop_format_etc()) {
            let hdrop = HDROP(medium.u.hGlobal.0);
            for i in 0..DragQueryFileW(hdrop, u32::MAX, None) {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; (len + 1) as usize];
                    let got = DragQueryFileW(hdrop, i, Some(&mut buf));
                    if got > 0 {
                        files.push(String::from_utf16_lossy(&buf[..got as usize]));
                    }
                }
            }
            ReleaseStgMedium(&mut medium);
        }
    }
    files
}

/// Ctrl and Shift as the drop should see them. A source that does not allow moving gets a copy,
/// and one that only allows moving is moved, unless Ctrl asks for a copy.
fn drop_keys(keys: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) -> (bool, bool) {
    if (allowed.0 & DROPEFFECT_MOVE.0) == 0 {
        return (true, false);
    }
    let ctrl = (keys.0 & MK_CONTROL.0) != 0;
    if (allowed.0 & DROPEFFECT_COPY.0) == 0 && !ctrl {
        return (false, true);
    }
    (ctrl, (keys.0 & MK_SHIFT.0) != 0)
}

impl ExplorerDropTarget {
    fn effect(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
        let dragged = self.dragged.borrow();
        let Some(dragged) = dragged.as_ref() else {
            return DROPEFFECT_NONE;
        };
        let sources = &dragged.paths;
        let (ctrl, shift) = drop_keys(keys, allowed);
        let wanted = (self.effect_at)(self.hwnd, POINT { x: pt.x, y: pt.y }, sources, ctrl, shift);
        if sources.is_empty() {
            // Only a folder can take them.
            let is_folder = wanted == DROPEFFECT_COPY || wanted == DROPEFFECT_MOVE;
            let copy = DROPEFFECT(DROPEFFECT_COPY.0 & allowed.0);
            return match is_folder {
                true if copy == DROPEFFECT_NONE => DROPEFFECT(DROPEFFECT_MOVE.0 & allowed.0),
                true => copy,
                false => DROPEFFECT_NONE,
            };
        }
        // Pinning a folder shows as a link, which not every source offers.
        let wanted = if wanted == DROPEFFECT_LINK && (allowed.0 & DROPEFFECT_LINK.0) == 0 {
            DROPEFFECT_COPY
        } else {
            wanted
        };
        DROPEFFECT(wanted.0 & allowed.0)
    }

    fn hover(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) {
        unsafe {
            if !effect.is_null() {
                *effect = self.effect(keys, pt, *effect);
            }
            if self.dragged.borrow().is_some() {
                let _ = PostMessageW(
                    self.hwnd,
                    WM_EXPLORER_DRAG_OVER,
                    WPARAM(pt.x as isize as usize),
                    LPARAM(pt.y as isize),
                );
            }
        }
    }
}

impl IDropTarget_Impl for ExplorerDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Option<&IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let by_right = (grfkeystate.0 & MK_RBUTTON.0) != 0;
        *self.dragged.borrow_mut() = pdataobj.and_then(|obj| {
            let paths = match unsafe { obj.QueryGetData(&hdrop_format_etc()) } {
                S_OK => one_per_drive(&dragged_files(obj)),
                _ => Vec::new(),
            };
            (!paths.is_empty() || offers_new_files(obj)).then_some(Dragged { paths, by_right })
        });
        self.hover(grfkeystate, pt, pdweffect);
        Ok(())
    }

    fn DragOver(
        &self,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        self.hover(grfkeystate, pt, pdweffect);
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        *self.dragged.borrow_mut() = None;
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_EXPLORER_DRAG_LEAVE, WPARAM(0), LPARAM(0));
        }
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Option<&IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let allowed = if pdweffect.is_null() {
            DROPEFFECT_COPY
        } else {
            unsafe { *pdweffect }
        };
        let effect = self.effect(grfkeystate, pt, allowed);
        let dragged = self.dragged.borrow_mut().take();
        let by_right = dragged.as_ref().is_some_and(|dragged| dragged.by_right);
        if let (Some(obj), Some(new)) = (pdataobj, dragged.filter(|dragged| dragged.paths.is_empty())) {
            let folder = (self.folder_at)(self.hwnd, POINT { x: pt.x, y: pt.y });
            let done = folder
                .filter(|_| effect != DROPEFFECT_NONE)
                .and_then(|folder| drop_on_folder(&folder, obj, &new, grfkeystate, *pt, allowed).ok());
            unsafe {
                if !pdweffect.is_null() {
                    *pdweffect = done.unwrap_or(DROPEFFECT_NONE);
                }
                let _ = PostMessageW(self.hwnd, WM_EXPLORER_DRAG_LEAVE, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        let files = match pdataobj {
            Some(obj) if effect != DROPEFFECT_NONE => dragged_files(obj),
            _ => Vec::new(),
        };
        let effect = if files.is_empty() { DROPEFFECT_NONE } else { effect };
        // We move the files ourselves. A source that is told "move" may delete them too, even
        // while they are still being copied.
        let reported = if effect == DROPEFFECT_MOVE || by_right { DROPEFFECT_NONE } else { effect };
        unsafe {
            if !pdweffect.is_null() {
                *pdweffect = reported;
            }
            if files.is_empty() {
                let _ = PostMessageW(self.hwnd, WM_EXPLORER_DRAG_LEAVE, WPARAM(0), LPARAM(0));
                return Ok(());
            }
            let (ctrl_held, shift_held) = drop_keys(grfkeystate, allowed);
            let ptr = Box::into_raw(Box::new(DropPayload {
                files,
                screen_x: pt.x,
                screen_y: pt.y,
                ctrl_held,
                shift_held,
                by_right,
            }));
            if PostMessageW(self.hwnd, WM_EXPLORER_DROP, WPARAM(0), LPARAM(ptr as isize)).is_err() {
                drop(Box::from_raw(ptr));
            }
        }
        Ok(())
    }
}

pub fn register_drop_target(hwnd: HWND, effect_at: DropEffectAt, folder_at: FolderAt) -> bool {
    let target: IDropTarget = ExplorerDropTarget {
        hwnd,
        effect_at,
        folder_at,
        dragged: RefCell::new(None),
    }
    .into();
    unsafe { RegisterDragDrop(hwnd, &target).is_ok() }
}

pub fn unregister_drop_target(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

#[implement(IDropSource)]
struct ExplorerDropSource {
    button: MODIFIERKEYS_FLAGS,
}

impl IDropSource_Impl for ExplorerDropSource_Impl {
    fn QueryContinueDrag(
        &self,
        fescapepressed: BOOL,
        grfkeystate: MODIFIERKEYS_FLAGS,
    ) -> windows::core::HRESULT {
        if fescapepressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if (grfkeystate.0 & self.button.0) == 0 {
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> windows::core::HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// What the shell offers (`BHID_*`) for files that sit in different folders.
pub fn shell_object_for_files<T: Interface>(paths: &[String], handler: &GUID) -> Option<T> {
    let mut owned = OwnedPidlList(Vec::new());
    for path in paths {
        let wide = to_wide(&strip_extended_length_prefix(path));
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None) }.ok()?;
        owned.0.push(pidl);
    }
    let pidls: Vec<*const ITEMIDLIST> = owned.0.iter().map(|&p| p as *const _).collect();
    unsafe { SHCreateShellItemArrayFromIDLists(&pidls).ok()?.BindToHandler(None, handler).ok() }
}

/// The dragged files as the shell hands them out.
fn files_data_object(paths: &[String]) -> Option<IDataObject> {
    if !in_one_folder(paths) {
        return shell_object_for_files(paths, &BHID_DataObject);
    }
    unsafe {
        let first_w = to_wide(paths.first()?);
        let mut first_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(first_w.as_ptr()), None, &mut first_pidl, 0, None).is_err()
            || first_pidl.is_null()
        {
            return None;
        }

        let mut owned = OwnedPidlList(vec![first_pidl]);
        let mut first_child: *mut ITEMIDLIST = std::ptr::null_mut();
        let mut parent_copy_ptr: *mut ITEMIDLIST = std::ptr::null_mut();
        let mut child_ptrs: Vec<*const ITEMIDLIST> = Vec::new();

        if SHBindToParent::<IShellFolder>(first_pidl, Some(&mut first_child)).is_ok()
            && !first_child.is_null()
        {
            if let Some(parent_p) = Path::new(paths.first()?).parent() {
                let p_str = parent_p.to_string_lossy();
                let pw = to_wide(&p_str);
                let _ = SHParseDisplayName(PCWSTR(pw.as_ptr()), None, &mut parent_copy_ptr, 0, None);
                if !parent_copy_ptr.is_null() {
                    owned.0.push(parent_copy_ptr);
                }
            }
            child_ptrs.push(first_child as *const ITEMIDLIST);
            for extra in paths.iter().skip(1) {
                let ew = to_wide(extra);
                let mut ep: *mut ITEMIDLIST = std::ptr::null_mut();
                if SHParseDisplayName(PCWSTR(ew.as_ptr()), None, &mut ep, 0, None).is_ok()
                    && !ep.is_null()
                {
                    owned.0.push(ep);
                    let mut ec: *mut ITEMIDLIST = std::ptr::null_mut();
                    if SHBindToParent::<IShellFolder>(ep, Some(&mut ec)).is_ok() && !ec.is_null() {
                        child_ptrs.push(ec as *const ITEMIDLIST);
                    }
                }
            }
        }

        if !parent_copy_ptr.is_null() && !child_ptrs.is_empty() {
            SHCreateDataObject(Some(parent_copy_ptr as *const _), Some(&child_ptrs), None)
        } else {
            let full_ptrs: Vec<*const ITEMIDLIST> = vec![first_pidl as *const ITEMIDLIST];
            SHCreateDataObject(None, Some(&full_ptrs), None)
        }
        .ok()
    }
}

/// Initiates a synchronous OLE drag-and-drop operation for the given files/folders.
/// Must be called on the UI thread WITHOUT holding `STATE.lock()`.
pub fn start_drag_drop(paths: &[String], button: MODIFIERKEYS_FLAGS) -> DROPEFFECT {
    let Some(data_obj) = files_data_object(paths) else {
        return DROPEFFECT_NONE;
    };
    unsafe {
        let drop_src: IDropSource = ExplorerDropSource { button }.into();
        let mut effect = DROPEFFECT_NONE;
        let hr = DoDragDrop(
            &data_obj,
            &drop_src,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
            &mut effect,
        );
        if hr == DRAGDROP_S_DROP || hr == S_FALSE || hr == S_OK {
            effect
        } else {
            DROPEFFECT_NONE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_explorer::transfer::drop_effect;

    const ALL: DROPEFFECT = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
    const LEFT: MODIFIERKEYS_FLAGS = MK_LBUTTON;

    fn to_other_drive(_: HWND, _: POINT, files: &[String], ctrl: bool, shift: bool) -> DROPEFFECT {
        drop_effect(files, r"Q:\dest", ctrl, shift)
    }

    fn to_same_drive(_: HWND, _: POINT, files: &[String], ctrl: bool, shift: bool) -> DROPEFFECT {
        drop_effect(files, &dragged_file(), ctrl, shift)
    }

    fn dragged_file() -> String {
        std::env::current_exe().unwrap().to_string_lossy().to_string()
    }

    fn to_pin(_: HWND, _: POINT, _: &[String], _: bool, _: bool) -> DROPEFFECT {
        DROPEFFECT_LINK
    }

    /// Drags a real file over a target: (pointer while over it, what the
    /// source is told after the drop).
    fn drag(effect_at: DropEffectAt, keys: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) -> (DROPEFFECT, DROPEFFECT) {
        assert!(init_ole());
        let target: IDropTarget = ExplorerDropTarget {
            hwnd: HWND::default(),
            effect_at,
            folder_at: |_, _| None,
            dragged: RefCell::new(None),
        }
        .into();
        let pt = POINTL::default();
        let obj = files_data_object(&[dragged_file()]).unwrap();
        unsafe {
            let mut entered = allowed;
            target.DragEnter(&obj, keys, pt, &mut entered).unwrap();
            let mut over = allowed;
            target.DragOver(keys, pt, &mut over).unwrap();
            assert_eq!(entered, over);
            let mut dropped = allowed;
            target.Drop(&obj, keys, pt, &mut dropped).unwrap();
            (over, dropped)
        }
    }

    #[test]
    fn pointer_shows_copy_to_another_drive_and_move_within_one() {
        assert_eq!(drag(to_other_drive, LEFT, ALL).0, DROPEFFECT_COPY);
        assert_eq!(drag(to_other_drive, LEFT | MK_SHIFT, ALL).0, DROPEFFECT_MOVE);
        assert_eq!(drag(to_same_drive, LEFT, ALL).0, DROPEFFECT_MOVE);
        assert_eq!(drag(to_same_drive, LEFT | MK_CONTROL, ALL).0, DROPEFFECT_COPY);
    }

    #[test]
    fn source_is_never_told_to_delete_what_was_dropped() {
        assert_eq!(drag(to_other_drive, LEFT, ALL).1, DROPEFFECT_COPY);
        assert_eq!(drag(to_same_drive, LEFT, ALL).1, DROPEFFECT_NONE);
    }

    #[test]
    fn a_source_that_forbids_moving_gets_a_copy() {
        assert_eq!(drag(to_same_drive, LEFT, DROPEFFECT_COPY).0, DROPEFFECT_COPY);
        assert_eq!(drop_keys(LEFT, DROPEFFECT_COPY), (true, false));
    }

    #[test]
    fn a_source_that_only_allows_moving_is_moved_unless_ctrl_asks_for_a_copy() {
        assert_eq!(drag(to_other_drive, LEFT, DROPEFFECT_MOVE).0, DROPEFFECT_MOVE);
        assert_eq!(drag(to_other_drive, LEFT | MK_CONTROL, DROPEFFECT_MOVE).0, DROPEFFECT_NONE);
    }

    #[test]
    fn dragging_files_from_different_folders_keeps_each_path() {
        assert!(init_ole());
        let paths = [r"C:\Windows\explorer.exe", r"C:\Windows\System32\cmd.exe"].map(String::from);
        let dragged = dragged_files(&files_data_object(&paths).unwrap());
        assert_eq!(
            dragged.iter().map(|p| p.to_lowercase()).collect::<Vec<_>>(),
            paths.iter().map(|p| p.to_lowercase()).collect::<Vec<_>>()
        );
    }

    fn attachment_folder() -> PathBuf {
        std::env::temp_dir().join(format!("my-explorer-attachment-{}", std::process::id()))
    }

    /// A file inside a ZIP archive has no path of its own, just like an attachment in a mail
    /// program.
    #[test]
    fn a_file_without_a_path_is_saved_in_the_folder_it_is_dropped_on() {
        assert!(init_ole());
        let (dir, dest) = (attachment_folder(), attachment_folder().join("dest"));
        fs::create_dir_all(&dest).unwrap();
        fs::write(dir.join("inside.txt"), "hello").unwrap();
        let zip = dir.join("mail.zip");
        let made = std::process::Command::new("tar")
            .args(["-a", "-c", "-f"])
            .arg(&zip)
            .arg("-C")
            .arg(&dir)
            .arg("inside.txt")
            .status();
        assert!(made.unwrap().success());

        let target: IDropTarget = ExplorerDropTarget {
            hwnd: HWND::default(),
            effect_at: |_, _, files, ctrl, shift| drop_effect(files, "C:\\", ctrl, shift),
            folder_at: |_, _| Some(attachment_folder().join("dest").to_string_lossy().into_owned()),
            dragged: RefCell::new(None),
        }
        .into();
        let path = to_wide(&zip.join("inside.txt").to_string_lossy());
        let (over, dropped) = unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).unwrap();
            let obj: IDataObject = item.BindToHandler(None, &BHID_DataObject).unwrap();
            let pt = POINTL::default();
            let mut over = DROPEFFECT_COPY;
            target.DragEnter(&obj, LEFT, pt, &mut over).unwrap();
            let mut dropped = DROPEFFECT_COPY;
            target.Drop(&obj, MODIFIERKEYS_FLAGS(0), pt, &mut dropped).unwrap();
            (over, dropped)
        };
        let saved = fs::read_to_string(dest.join("inside.txt"));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!((over, dropped), (DROPEFFECT_COPY, DROPEFFECT_COPY));
        assert_eq!(saved.unwrap(), "hello");
    }

    #[test]
    fn pinning_shows_a_link_when_the_source_offers_one() {
        assert_eq!(drag(to_pin, LEFT, ALL).0, DROPEFFECT_LINK);
        assert_eq!(drag(to_pin, LEFT, DROPEFFECT_COPY).0, DROPEFFECT_COPY);
    }
}
