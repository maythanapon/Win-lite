#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod d2d;
#[cfg(windows)]
mod fs_win;
#[cfg(windows)]
mod search;
#[cfg(windows)]
mod shell_menu;
#[cfg(windows)]
mod ui;
#[cfg(windows)]
mod vectors;

/// Sends a path to the open window. `None` if there is no window, `Some(false)` if it was not
/// ready.
#[cfg(windows)]
fn send_to_window(kind: usize, path: &str) -> Option<bool> {
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, SendMessageW, WM_COPYDATA,
    };

    let class = fs_win::to_wide(ui::WINDOW_CLASS_NAME);
    let window = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }.ok()?;
    if window.0.is_null() {
        return None;
    }
    let data = COPYDATASTRUCT {
        dwData: kind,
        cbData: path.len() as u32,
        lpData: path.as_ptr() as *mut c_void,
    };
    unsafe {
        // Only the program the user just started may pass on the focus.
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let data = LPARAM(&data as *const _ as isize);
        Some(SendMessageW(window, WM_COPYDATA, WPARAM(0), data).0 != 0)
    }
}

#[cfg(windows)]
fn main() {
    std::panic::set_hook(Box::new(|info| {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let dir = std::path::PathBuf::from(local).join("MyExplorer");
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("last_panic.log"), format!("{info}\n"));
        }
    }));
    use rust_explorer::model::{Location, TabState};
    use rust_explorer::nav::rebuild_filtered_indices;
    use std::time::{Duration, Instant};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    use windows::Win32::System::Threading::CreateMutexW;

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--self-test") {
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
        let out_path = args
            .windows(2)
            .find(|w| w[0] == "--self-test-out")
            .map(|w| w[1].clone());

        let t0 = Instant::now();
        let drives = fs_win::enumerate_drives();
        let sample_dir = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".to_string());
        let mut tab = TabState::new(Location::Dir(sample_dir.clone()));
        tab.entries = fs_win::read_dir_entries(&sample_dir, false).unwrap_or_default().into();
        rebuild_filtered_indices(&mut tab);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let (ws_mb, priv_mb) = fs_win::get_memory_usage_mb();

        let report = format!(
            "MyExplorer self-test OK\n\
             Drives detected: {}\n\
             Sample dir entries: {}\n\
             Enum + read + sort time: {:.2} ms\n\
             Memory: {:.2} MB WorkingSet / {:.2} MB Private\n",
            drives.len(),
            tab.filtered_indices.len(),
            elapsed_ms,
            ws_mb,
            priv_mb
        );
        if let Some(p) = out_path {
            let _ = std::fs::write(p, &report);
        }
        print!("{report}");
        return;
    }

    let new_window = args.iter().any(|a| a == "--new-window");
    let select_file = args
        .windows(2)
        .find(|w| w[0] == "--select")
        .map(|w| w[1].trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty());

    let mut initial_dir = None;
    let mut skip_next = false;
    for arg in args.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--select" || arg == "--self-test-out" {
            skip_next = true;
            continue;
        }
        if arg.starts_with("--") {
            continue;
        }
        initial_dir = rust_explorer::model::folder_argument(arg);
        if initial_dir.is_some() {
            break;
        }
    }

    if let Some(target) = initial_dir.as_deref() {
        if rust_explorer::model::is_virtual_shell_path(target) {
            let _ = std::process::Command::new("explorer.exe")
                .arg(target)
                .spawn();
            return;
        }
    }

    // Another program may have asked for a file in this folder, and tells which one after this
    // app has started.
    let asked_folder = initial_dir.clone().filter(|_| !new_window && select_file.is_none());
    let wait_for_selection = |folder: String| {
        rust_explorer::show_in_folder::wait_for_selection(&folder, Duration::from_secs(3))
    };

    if !new_window {
        let mutex_name = fs_win::to_wide("Local\\MyExplorerSingleInstanceMutex");
        let _mutex = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let sent = if let Some(file) = &select_file {
                send_to_window(ui::COPYDATA_SELECT_PATH, file)
            } else {
                let dir = initial_dir.as_deref().unwrap_or("This PC");
                send_to_window(ui::COPYDATA_OPEN_PATH, dir)
            };
            if sent.is_some() {
                // Not on another thread: Windows holds the request back until this one is idle.
                if let Some(file) = asked_folder.and_then(wait_for_selection) {
                    send_to_window(ui::COPYDATA_SELECT_PATH, &file);
                }
                return;
            }
        }
    }

    if let Some(folder) = asked_folder {
        std::thread::spawn(move || {
            let Some(file) = wait_for_selection(folder) else {
                return;
            };
            // The window may still be starting.
            for _ in 0..50 {
                if send_to_window(ui::COPYDATA_SELECT_PATH, &file) == Some(true) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }

    if let Err(err) = ui::run_explorer(initial_dir, select_file) {
        eprintln!("MyExplorer error: {err}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    println!("my-explorer binary targets Windows (x86_64 / i686 / aarch64). Run `cargo test --lib` on Linux.");
}
