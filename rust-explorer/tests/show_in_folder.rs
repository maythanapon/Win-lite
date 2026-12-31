//! Asks for a file to be selected the way Windows does it for other programs. Needs a running
//! desktop, because that keeps the list of shell windows.
#![cfg(windows)]

use rust_explorer::show_in_folder::wait_for_selection;
use std::time::Duration;
use windows::core::{Interface, GUID, HSTRING, VARIANT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IServiceProvider, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Variant::InitVariantFromBuffer;
use windows::Win32::UI::Shell::{
    ILFindLastID, ILGetSize, IShellView, IShellWindows, IWebBrowserApp, SHParseDisplayName, ShellWindows,
    SVSI_SELECT, SWC_BROWSER, SWFO_NEEDDISPATCH,
};

#[test]
fn another_program_can_select_a_file() {
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("show in folder");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("found me.txt");
    std::fs::write(&file, "x").unwrap();

    let folder_text = folder.to_string_lossy().into_owned();
    let listener = {
        let folder = folder_text.clone();
        std::thread::spawn(move || wait_for_selection(&folder, Duration::from_secs(5)))
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
        let list = |path: &str| {
            let mut list = std::ptr::null_mut();
            SHParseDisplayName(&HSTRING::from(path), None, &mut list, 0, None).unwrap();
            list
        };
        let folder_list = list(&folder_text);
        let location =
            InitVariantFromBuffer(folder_list as *const _, ILGetSize(Some(folder_list))).unwrap();
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).unwrap();
        let mut hwnd = 0;
        let find = || {
            std::thread::sleep(Duration::from_millis(50));
            windows
                .FindWindowSW(&location, &VARIANT::default(), SWC_BROWSER, &mut hwnd, SWFO_NEEDDISPATCH)
                .ok()
        };
        let window = std::iter::repeat_with(find).take(60).flatten().next().expect("not listed");
        let window: IWebBrowserApp = window.cast().unwrap();
        let view: IShellView =
            window.cast::<IServiceProvider>().unwrap().QueryService(&GUID::zeroed()).unwrap();
        let item = ILFindLastID(list(&file.to_string_lossy()));
        view.SelectItem(item, SVSI_SELECT.0 as u32).unwrap();
    }
    assert_eq!(listener.join().unwrap(), Some(file.to_string_lossy().into_owned()));
}
