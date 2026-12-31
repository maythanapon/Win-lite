//! Lets other programs' "Show in folder" select the file here.
//!
//! They ask Windows to open the folder, which starts this app with only the folder. Windows then
//! waits up to 20 seconds for a window of that folder to appear in its list of shell windows, and
//! tells that window which file to select. So this puts an entry in the list for a moment.
//! The Files app (MIT licence) does the same.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{implement, w, IUnknownImpl, Interface, Result, BSTR, GUID, HRESULT, HSTRING, PCWSTR, VARIANT};
use windows::Win32::Foundation::{BOOL, DISP_E_MEMBERNOTFOUND, DISP_E_UNKNOWNNAME, E_NOTIMPL, HWND, LPARAM, RECT, SHANDLE_PTR, VARIANT_BOOL};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDispatch, IDispatch_Impl,
    IServiceProvider, IServiceProvider_Impl, ITypeInfo, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO,
};
use windows::Win32::System::Ole::IOleWindow_Impl;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::InitVariantFromBuffer;
use windows::Win32::UI::Controls::LPFNSVADDPROPSHEETPAGE;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ILCombine, ILFree, ILGetSize, IShellBrowser, IShellView, IShellView_Impl, IShellWindows,
    IWebBrowserApp, IWebBrowserApp_Impl, IWebBrowser_Impl,
    SHGetNameFromIDList, SHParseDisplayName, ShellWindows, FOLDERSETTINGS, SIGDN_FILESYSPATH,
    SVSI_SELECT, SWC_BROWSER, _SVGIO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW,
    MSG, PM_REMOVE, QS_ALLINPUT, WINDOW_EX_STYLE, WINDOW_STYLE,
};

/// A Windows item list, freed when dropped.
struct ItemList(*mut ITEMIDLIST);

impl ItemList {
    fn of(path: &str) -> Result<Self> {
        let mut list = std::ptr::null_mut();
        unsafe { SHParseDisplayName(&HSTRING::from(path), None, &mut list, 0, None)? };
        Ok(Self(list))
    }

    fn path(&self) -> Option<String> {
        unsafe {
            let text = SHGetNameFromIDList(self.0, SIGDN_FILESYSPATH).ok()?;
            let path = text.to_string().ok();
            CoTaskMemFree(Some(text.0 as *const _));
            path
        }
    }
}

impl Drop for ItemList {
    fn drop(&mut self) {
        unsafe { ILFree(Some(self.0)) };
    }
}

fn no<T>() -> Result<T> {
    Err(E_NOTIMPL.into())
}

/// Stands in for the folder's window. Windows gets from `Document` to `SelectItem`; the rest only has
/// to exist.
#[implement(IWebBrowserApp, IServiceProvider, IShellView)]
struct FolderWindow {
    hwnd: HWND,
    folder: ItemList,
    selected: Arc<Mutex<Option<String>>>,
}

impl IDispatch_Impl for FolderWindow_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        no()
    }
    fn GetIDsOfNames(&self, _: *const GUID, _: *const PCWSTR, _: u32, _: u32, _: *mut i32) -> Result<()> {
        Err(DISP_E_UNKNOWNNAME.into())
    }
    fn Invoke(
        &self,
        _: i32,
        _: *const GUID,
        _: u32,
        _: DISPATCH_FLAGS,
        _: *const DISPPARAMS,
        _: *mut VARIANT,
        _: *mut EXCEPINFO,
        _: *mut u32,
    ) -> Result<()> {
        Err(DISP_E_MEMBERNOTFOUND.into())
    }
}

impl IWebBrowser_Impl for FolderWindow_Impl {
    fn GoBack(&self) -> Result<()> {
        no()
    }
    fn GoForward(&self) -> Result<()> {
        no()
    }
    fn GoHome(&self) -> Result<()> {
        no()
    }
    fn GoSearch(&self) -> Result<()> {
        no()
    }
    fn Navigate(&self, _: &BSTR, _: *const VARIANT, _: *const VARIANT, _: *const VARIANT, _: *const VARIANT) -> Result<()> {
        no()
    }
    fn Refresh(&self) -> Result<()> {
        no()
    }
    fn Refresh2(&self, _: *const VARIANT) -> Result<()> {
        no()
    }
    fn Stop(&self) -> Result<()> {
        no()
    }
    fn Application(&self) -> Result<IDispatch> {
        no()
    }
    fn Parent(&self) -> Result<IDispatch> {
        no()
    }
    fn Container(&self) -> Result<IDispatch> {
        no()
    }
    fn Document(&self) -> Result<IDispatch> {
        let mut this = std::ptr::null_mut();
        unsafe {
            self.QueryInterface(&IDispatch::IID, &mut this).ok()?;
            Ok(IDispatch::from_raw(this))
        }
    }
    fn TopLevelContainer(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn Type(&self) -> Result<BSTR> {
        no()
    }
    fn Left(&self) -> Result<i32> {
        no()
    }
    fn SetLeft(&self, _: i32) -> Result<()> {
        no()
    }
    fn Top(&self) -> Result<i32> {
        no()
    }
    fn SetTop(&self, _: i32) -> Result<()> {
        no()
    }
    fn Width(&self) -> Result<i32> {
        no()
    }
    fn SetWidth(&self, _: i32) -> Result<()> {
        no()
    }
    fn Height(&self) -> Result<i32> {
        no()
    }
    fn SetHeight(&self, _: i32) -> Result<()> {
        no()
    }
    fn LocationName(&self) -> Result<BSTR> {
        no()
    }
    fn LocationURL(&self) -> Result<BSTR> {
        no()
    }
    fn Busy(&self) -> Result<VARIANT_BOOL> {
        no()
    }
}

impl IWebBrowserApp_Impl for FolderWindow_Impl {
    fn Quit(&self) -> Result<()> {
        no()
    }
    fn ClientToWindow(&self, _: *mut i32, _: *mut i32) -> Result<()> {
        no()
    }
    fn PutProperty(&self, _: &BSTR, _: &VARIANT) -> Result<()> {
        no()
    }
    fn GetProperty(&self, _: &BSTR) -> Result<VARIANT> {
        no()
    }
    fn Name(&self) -> Result<BSTR> {
        no()
    }
    fn HWND(&self) -> Result<SHANDLE_PTR> {
        Ok(SHANDLE_PTR(self.hwnd.0 as isize))
    }
    fn FullName(&self) -> Result<BSTR> {
        no()
    }
    fn Path(&self) -> Result<BSTR> {
        no()
    }
    fn Visible(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn SetVisible(&self, _: VARIANT_BOOL) -> Result<()> {
        no()
    }
    fn StatusBar(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn SetStatusBar(&self, _: VARIANT_BOOL) -> Result<()> {
        no()
    }
    fn StatusText(&self) -> Result<BSTR> {
        no()
    }
    fn SetStatusText(&self, _: &BSTR) -> Result<()> {
        no()
    }
    fn ToolBar(&self) -> Result<i32> {
        no()
    }
    fn SetToolBar(&self, _: i32) -> Result<()> {
        no()
    }
    fn MenuBar(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn SetMenuBar(&self, _: VARIANT_BOOL) -> Result<()> {
        no()
    }
    fn FullScreen(&self) -> Result<VARIANT_BOOL> {
        no()
    }
    fn SetFullScreen(&self, _: VARIANT_BOOL) -> Result<()> {
        no()
    }
}

impl IServiceProvider_Impl for FolderWindow_Impl {
    fn QueryService(&self, _: *const GUID, riid: *const GUID, out: *mut *mut core::ffi::c_void) -> Result<()> {
        unsafe { self.QueryInterface(riid, out).ok() }
    }
}

impl IOleWindow_Impl for FolderWindow_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.hwnd)
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        no()
    }
}

impl IShellView_Impl for FolderWindow_Impl {
    fn TranslateAccelerator(&self, _: *const MSG) -> HRESULT {
        E_NOTIMPL
    }
    fn EnableModeless(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn UIActivate(&self, _: u32) -> Result<()> {
        Ok(())
    }
    fn Refresh(&self) -> Result<()> {
        Ok(())
    }
    fn CreateViewWindow(
        &self,
        _: Option<&IShellView>,
        _: *const FOLDERSETTINGS,
        _: Option<&IShellBrowser>,
        _: *const RECT,
    ) -> Result<HWND> {
        no()
    }
    fn DestroyViewWindow(&self) -> Result<()> {
        Ok(())
    }
    fn GetCurrentInfo(&self) -> Result<FOLDERSETTINGS> {
        Ok(FOLDERSETTINGS::default())
    }
    fn AddPropertySheetPages(&self, _: u32, _: LPFNSVADDPROPSHEETPAGE, _: LPARAM) -> Result<()> {
        no()
    }
    fn SaveViewState(&self) -> Result<()> {
        Ok(())
    }
    fn SelectItem(&self, item: *const ITEMIDLIST, flags: u32) -> Result<()> {
        if item.is_null() || flags & SVSI_SELECT.0 as u32 == 0 {
            return Ok(());
        }
        let file = ItemList(unsafe { ILCombine(Some(self.folder.0), Some(item)) });
        let mut selected = self.selected.lock().unwrap();
        if selected.is_none() {
            *selected = file.path();
        }
        Ok(())
    }
    fn GetItemObject(&self, _: &_SVGIO, _: *const GUID, _: *mut *mut core::ffi::c_void) -> Result<()> {
        no()
    }
}

/// Waits until a program asks to select a file in `folder`, for at most `wait`. Returns the path of
/// the first file. Call it on a thread of its own.
pub fn wait_for_selection(folder: &str, wait: Duration) -> Option<String> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let selected = listen(folder, wait).ok().flatten();
        CoUninitialize();
        selected
    }
}

unsafe fn listen(folder: &str, wait: Duration) -> Result<Option<String>> {
    let list = ItemList::of(folder)?;
    let location = InitVariantFromBuffer(list.0 as *const _, ILGetSize(Some(list.0)))?;
    let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
    // Never shown. Windows drops entries without a window.
    let style = (WINDOW_EX_STYLE(0), WINDOW_STYLE(0));
    let hwnd = CreateWindowExW(style.0, w!("STATIC"), None, style.1, 0, 0, 0, 0, None, None, None, None)?;
    let selected = Arc::new(Mutex::new(None));
    let window: IWebBrowserApp = FolderWindow { hwnd, folder: list, selected: selected.clone() }.into();

    // Programs look for the folder as soon as an entry is added, so its place has to be known by
    // then. `Register` completes the pending entry of this thread.
    let thread = GetCurrentThreadId() as i32;
    let pending = windows.RegisterPending(thread, &location, &VARIANT::default(), SWC_BROWSER);
    let cookie = windows.Register(&window, hwnd.0 as i32, SWC_BROWSER);
    if let (Ok(pending), true) = (&pending, pending != cookie) {
        let _ = windows.Revoke(*pending);
    }
    if let Ok(cookie) = cookie {
        if windows.OnNavigate(cookie, &location).is_ok() {
            let end = Instant::now() + wait;
            while selected.lock().unwrap().is_none() && Instant::now() < end {
                let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
                MsgWaitForMultipleObjects(None, false, left, QS_ALLINPUT);
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
        }
        let _ = windows.Revoke(cookie);
    }
    let _ = DestroyWindow(hwnd);
    cookie?;
    let path = selected.lock().unwrap().take();
    Ok(path)
}
