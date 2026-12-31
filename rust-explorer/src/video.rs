//! Plays a video inside the preview with the player that is built into Windows.

use crate::nav::strip_extended_length_prefix;
use std::mem::transmute;
use windows::core::{implement, s, w, Interface, HRESULT, HSTRING, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::Media::MediaFoundation::{
    IMFPMediaPlayer, IMFPMediaPlayerCallback, IMFPMediaPlayerCallback_Impl, MFP_CREATION_OPTIONS,
    MFP_EVENT_HEADER, MFP_EVENT_TYPE_ERROR, MFP_EVENT_TYPE_PLAYBACK_ENDED, MFP_MEDIAPLAYER_STATE_PLAYING,
    MFP_OPTION_NONE, MFP_POSITIONTYPE_100NS,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetParent, MoveWindow, PostMessageW,
    RegisterClassW, HTTRANSPARENT, WINDOW_EX_STYLE, WM_APP, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT,
    WNDCLASSW, WS_CHILD, WS_VISIBLE,
};

/// The player needs attention. `wParam` is one of the `VIDEO_` values.
pub const WM_EXPLORER_VIDEO: u32 = WM_APP + 22;
pub const VIDEO_CHANGED: usize = 0;
pub const VIDEO_FAILED: usize = 1;
pub const VIDEO_ENDED: usize = 2;
pub const VIDEO_REDRAW: usize = 3;

const TICKS_PER_SECOND: f64 = 10_000_000.0;
const CLASS: PCWSTR = w!("MyExplorerVideo");

type CreatePlayer = unsafe extern "system" fn(
    url: PCWSTR,
    start: BOOL,
    options: MFP_CREATION_OPTIONS,
    callback: *mut std::ffi::c_void,
    window: HWND,
    player: *mut Option<IMFPMediaPlayer>,
) -> HRESULT;

#[implement(IMFPMediaPlayerCallback)]
struct Events {
    parent: HWND,
}

impl IMFPMediaPlayerCallback_Impl for Events_Impl {
    fn OnMediaPlayerEvent(&self, event: *const MFP_EVENT_HEADER) {
        let Some(event) = (unsafe { event.as_ref() }) else { return };
        let what = match event.eEventType {
            MFP_EVENT_TYPE_ERROR => VIDEO_FAILED,
            _ if event.hrEvent.is_err() => VIDEO_FAILED,
            MFP_EVENT_TYPE_PLAYBACK_ENDED => VIDEO_ENDED,
            _ => VIDEO_CHANGED,
        };
        let _ = unsafe { PostMessageW(self.parent, WM_EXPLORER_VIDEO, WPARAM(what), LPARAM(0)) };
    }
}

pub struct VideoPlayer {
    path: String,
    window: HWND,
    place: RECT,
    player: IMFPMediaPlayer,
}

impl VideoPlayer {
    /// Starts playing `path` at `place` in `parent`, which gets `WM_EXPLORER_VIDEO`.
    pub fn open(parent: HWND, place: RECT, path: &str) -> Option<Self> {
        unsafe {
            // Not every edition of Windows has the player, so it is not linked.
            let library = LoadLibraryExW(w!("mfplay.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let create = GetProcAddress(library, s!("MFPCreateMediaPlayer"))?;
            let create: CreatePlayer = transmute(create);

            let window = child_window(parent, place)?;
            let events: IMFPMediaPlayerCallback = Events { parent }.into();
            let url = HSTRING::from(strip_extended_length_prefix(path));
            let mut player = None;
            let result = create(
                PCWSTR(url.as_ptr()),
                true.into(),
                MFP_OPTION_NONE,
                events.as_raw(),
                window,
                &mut player,
            );
            match player {
                Some(player) if result.is_ok() => Some(Self { path: path.to_string(), window, place, player }),
                _ => {
                    let _ = DestroyWindow(window);
                    None
                }
            }
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn move_to(&mut self, place: RECT) {
        if self.place != place {
            self.place = place;
            let (width, height) = (place.right - place.left, place.bottom - place.top);
            let _ = unsafe { MoveWindow(self.window, place.left, place.top, width, height, true) };
            self.redraw();
        }
    }

    pub fn redraw(&self) {
        let _ = unsafe { self.player.UpdateVideo() };
    }

    pub fn is_playing(&self) -> bool {
        unsafe { self.player.GetState() }.is_ok_and(|state| state == MFP_MEDIAPLAYER_STATE_PLAYING)
    }

    pub fn play_or_pause(&self) {
        let _ = match self.is_playing() {
            true => unsafe { self.player.Pause() },
            false => unsafe { self.player.Play() },
        };
    }

    /// Seconds played, and seconds in all.
    pub fn time(&self) -> (f64, f64) {
        let seconds = |value: windows::core::Result<PROPVARIANT>| {
            value.and_then(|value| i64::try_from(&value)).map_or(0.0, |ticks| ticks as f64 / TICKS_PER_SECOND)
        };
        unsafe {
            (
                seconds(self.player.GetPosition(&MFP_POSITIONTYPE_100NS)),
                seconds(self.player.GetDuration(&MFP_POSITIONTYPE_100NS)),
            )
        }
    }

    /// Goes to a part of the video, from 0 to 1.
    pub fn go_to(&self, part: f64) {
        let ticks = (self.time().1 * part.clamp(0.0, 1.0) * TICKS_PER_SECOND) as i64;
        let _ = unsafe { self.player.SetPosition(&MFP_POSITIONTYPE_100NS, &PROPVARIANT::from(ticks)) };
    }

    /// Back to the start, ready to play again.
    pub fn rewind(&self) {
        let _ = unsafe { self.player.Stop() };
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        unsafe {
            let _ = self.player.Shutdown();
            let _ = DestroyWindow(self.window);
        }
    }
}

unsafe fn child_window(parent: HWND, place: RECT) -> Option<HWND> {
    let instance = GetModuleHandleW(None).ok()?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: CLASS,
        ..Default::default()
    };
    // Fails after the first time, which is fine.
    RegisterClassW(&class);
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    CreateWindowExW(
        WINDOW_EX_STYLE(0),
        CLASS,
        None,
        WS_CHILD | WS_VISIBLE,
        place.left,
        place.top,
        width,
        height,
        parent,
        None,
        instance,
        None,
    )
    .ok()
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // The main window handles the mouse.
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let _ = ValidateRect(hwnd, None);
            if let Ok(parent) = GetParent(hwnd) {
                let _ = PostMessageW(parent, WM_EXPLORER_VIDEO, WPARAM(VIDEO_REDRAW), LPARAM(0));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
