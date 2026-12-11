//! Plain Win32: single instance, DPI, notification from threads, window procedure, timers,
//! message loop, popup menu and tooltip.
use std::cell::RefCell;
use std::rc::Rc;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM, ERROR_ALREADY_EXISTS,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ClientToScreen, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::{
    TOOLTIPS_CLASSW, TTF_ABSOLUTE, TTF_TRACK, TTM_ADDTOOLW, TTM_SETMAXTIPWIDTH,
    TTM_TRACKACTIVATE, TTM_TRACKPOSITION, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuRadioItem, HMENU, MF_BYPOSITION, MF_POPUP, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetMessageW, GetWindowRect, KillTimer, PostMessageW, PostQuitMessage, SendMessageW, SetForegroundWindow, SetTimer,
    ShowWindow, TrackPopupMenu, TranslateMessage, MA_NOACTIVATE, MF_CHECKED, MF_DISABLED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MSG, SW_HIDE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NULL, WM_RBUTTONUP,
    WM_TIMER, WS_EX_TOPMOST, WS_POPUP,
};

use crate::menu::{escape_label, MenuItem};

// ---- messages and timers ---------------------------------------------------------------------

/// The slow reader (Bluetooth + Logitech) has left a result.
pub const WM_SLOW_DONE: u32 = WM_APP + 1;
/// The fast reader (HyperX) has left a result.
pub const WM_FAST_DONE: u32 = WM_APP + 2;

/// Not exported by `windows`.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// The "Start with Windows" thread has finished.
pub const WM_AUTOSTART_DONE: u32 = WM_APP + 3;
/// The Logitech event listener has left a new reading.
pub const WM_LOGI_EVENT: u32 = WM_APP + 4;
/// The taskbar-buttons reader has left a result.
pub const WM_BUTTONS_DONE: u32 = WM_APP + 5;
/// Another process (setup, uninstall) asks the widget to quit.
pub const WM_REMOTE_QUIT: u32 = WM_APP + 6;
/// Another process (a second launch) asks the widget to open its device picker.
pub const WM_REMOTE_PICKER: u32 = WM_APP + 7;

/// Class of the widget's message-only window, looked up by other processes.
pub const MSG_CLASS: &str = "DevicesStatusWidgetMsg";

pub const TIMER_SLOW: usize = 1;
pub const TIMER_FAST: usize = 2;
pub const TIMER_WATCH: usize = 3;
pub const TIMER_ANIM: usize = 4;
pub const TIMER_BUTTONS: usize = 5;

pub const SLOW_INTERVAL_MS: u32 = 60_000;
/// HyperX headsets report power-off/charging instantly and querying them costs ~0.1 s: they are read often.
pub const FAST_INTERVAL_MS: u32 = 5_000;
/// First firing of the fast timer: offset by half a period so its ticks (2.5 s + k·5 s)
/// never coincide with the slow one's (multiples of 60 s) and do not contend for the SystemHid gate.
pub const FAST_PHASE_MS: u32 = 2_500;
/// Reposition and re-embed if Explorer restarts.
pub const WATCH_INTERVAL_MS: u32 = 1_000;
pub const ANIM_INTERVAL_MS: u32 = 33;
/// Re-read where the taskbar's buttons are (Widgets toggled, apps opened or closed).
pub const BUTTONS_INTERVAL_MS: u32 = 5_000;

// ---- single instance ---------------------------------------------------------------------------

pub const MUTEX_NAME: &str = "DevicesStatusWidget_SingleInstance";

/// Named mutex; released on drop.
pub struct SingleInstance(HANDLE);

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: the handle was created by CreateMutexW and is only closed here.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// `Some(guard)` if we are the first instance with that name; `None` if another exists (or it fails).
pub fn acquire_single_instance(name: &str) -> Option<SingleInstance> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and lives for the duration of the call.
    unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(wide.as_ptr())).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return None;
        }
        Some(SingleInstance(handle))
    }
}

// ---- DPI -----------------------------------------------------------------------------------------

/// Per-Monitor-V2 (must be called before creating windows).
pub fn set_dpi_aware() -> bool {
    // SAFETY: no pointers.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() }
}

// ---- notification from other threads -----------------------------------------------------------------

/// `Send + Sync` closure that does `PostMessage(hwnd, msg)` (the HWND is stored as an integer).
pub fn post_notifier(hwnd: HWND, msg: u32) -> impl Fn() + Send + Sync + 'static {
    let raw = hwnd.0 as isize;
    move || {
        // SAFETY: if the window no longer exists, PostMessage simply fails.
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

// ---- window procedure ------------------------------------------------------------------

/// What the application implements; always called on the window thread.
/// The methods take `&self` (the implementation uses `RefCell`) because a modal menu re-enters
/// the window procedure while `on_context_menu` is still on the stack.
pub trait Handler {
    fn on_timer(&self, _id: usize) {}
    /// `WM_SLOW_DONE` / `WM_FAST_DONE`.
    fn on_message(&self, _msg: u32) {}
    /// Client coordinates in physical pixels.
    fn on_mouse_move(&self, _x: i32, _y: i32) {}
    fn on_mouse_leave(&self) {}
    /// Screen coordinates.
    fn on_context_menu(&self, _x: i32, _y: i32) {}
}

thread_local! {
    static HANDLER: RefCell<Option<Rc<dyn Handler>>> = const { RefCell::new(None) };
}

pub fn set_handler(h: Rc<dyn Handler>) {
    HANDLER.with(|c| *c.borrow_mut() = Some(h));
}

fn handler() -> Option<Rc<dyn Handler>> {
    HANDLER.with(|c| c.borrow().clone())
}

fn loword_i(l: isize) -> i32 {
    i32::from(l as u16 as i16)
}
fn hiword_i(l: isize) -> i32 {
    i32::from((l >> 16) as u16 as i16)
}

/// Pass to `dsw_shell::window::create_layered_window(class, Some(host::wndproc))`.
///
/// # Safety
/// This is a window procedure: only Windows calls it, with valid arguments.
pub unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            if let Some(h) = handler() {
                h.on_timer(wparam.0);
            }
            LRESULT(0)
        }
        WM_SLOW_DONE | WM_FAST_DONE | WM_AUTOSTART_DONE | WM_LOGI_EVENT | WM_BUTTONS_DONE | WM_REMOTE_QUIT
        | WM_REMOTE_PICKER => {
            if let Some(h) = handler() {
                h.on_message(msg);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // Requests WM_MOUSELEAVE to hide the tooltip on leave.
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut tme);
            if let Some(h) = handler() {
                h.on_mouse_move(loword_i(lparam.0), hiword_i(lparam.0));
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(h) = handler() {
                h.on_mouse_leave();
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let mut p = POINT { x: loword_i(lparam.0), y: hiword_i(lparam.0) };
            let _ = ClientToScreen(hwnd, &mut p);
            if let Some(h) = handler() {
                h.on_context_menu(p.x, p.y);
            }
            LRESULT(0)
        }
        // A click must not activate the window or steal focus from the taskbar.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // WM_DESTROY does not quit the app: the drawing window dies with Explorer and is recreated.
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Message-only window (never recreated): receives timers and thread notifications even if
/// the drawing window dies with Explorer.
pub fn create_message_window(class_name: &str) -> windows::core::Result<HWND> {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{RegisterClassW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW};
    let name = wide(class_name);
    // SAFETY: `name` lives for the duration of the calls.
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc); // if it already exists, it is reused
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(name.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        )
    }
}

// ---- timers and loop --------------------------------------------------------------------

pub fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: window timer without a callback (arrives as WM_TIMER).
    unsafe {
        SetTimer(Some(hwnd), id, ms, None);
    }
}

pub fn kill_timer(hwnd: HWND, id: usize) {
    // SAFETY: see set_timer.
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
}

/// Message loop until `PostQuitMessage`. Returns the exit code.
pub fn run_message_loop() -> i32 {
    let mut msg = MSG::default();
    // SAFETY: standard loop; GetMessageW returns 0 on WM_QUIT and -1 on error.
    unsafe {
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0).0;
            if r == 0 {
                return msg.wParam.0 as i32;
            }
            if r < 0 {
                return 1;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub fn quit() {
    // SAFETY: no pointers.
    unsafe { PostQuitMessage(0) }
}

pub fn destroy_window(hwnd: HWND) {
    // SAFETY: only from the thread that created it.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

// ---- popup menu ----------------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Appends `items` to `menu`; submenus are created recursively (Windows destroys them with the parent).
///
/// # Safety
/// `menu` must be a valid menu handle.
unsafe fn append_items(menu: HMENU, items: &[MenuItem]) {
    for (pos, it) in items.iter().enumerate() {
        match it {
            MenuItem::Separator => {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            MenuItem::Item { cmd, label, checked, enabled, radio } => {
                let mut flags = MF_STRING;
                if *checked && !*radio {
                    flags |= MF_CHECKED;
                }
                if !*enabled {
                    flags |= MF_DISABLED | MF_GRAYED;
                }
                let text = wide(&escape_label(label));
                let _ = AppendMenuW(menu, flags, *cmd as usize, PCWSTR(text.as_ptr()));
                if *checked && *radio {
                    // Radio bullet instead of a check mark.
                    let pos = pos as u32;
                    let _ = CheckMenuRadioItem(menu, pos, pos, pos, MF_BYPOSITION.0);
                }
            }
            MenuItem::Submenu { label, items } => {
                if let Ok(sub) = CreatePopupMenu() {
                    append_items(sub, items);
                    let text = wide(&escape_label(label));
                    let _ = AppendMenuW(menu, MF_POPUP | MF_STRING, sub.0 as usize, PCWSTR(text.as_ptr()));
                }
            }
        }
    }
}

/// Shows the menu at screen `(x, y)` and returns the chosen command (`None` if it was dismissed).
pub fn show_menu(hwnd: HWND, x: i32, y: i32, items: &[MenuItem]) -> Option<u32> {
    // SAFETY: the texts live until after AppendMenuW (which copies them); the menu (and its submenus) is destroyed at the end.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        append_items(menu, items);
        // Needed so the menu closes when clicking outside.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
            x,
            y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        if cmd.0 > 0 {
            Some(cmd.0 as u32)
        } else {
            None
        }
    }
}

// ---- tooltip -----------------------------------------------------------------------------------

/// "Tracking" tooltip control: we position and show it by hand, with multi-line text.
pub struct Tooltip {
    hwnd: HWND,
    owner: HWND,
    active: bool,
    /// Size of the bubble the last time it was shown (0x0 until then).
    size: (i32, i32),
}

const TIP_ID: usize = 1;

impl Tooltip {
    pub fn new(owner: HWND) -> Option<Tooltip> {
        // SAFETY: creates a standard control; the TOOLINFO is only read during the call.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                TOOLTIPS_CLASSW,
                PCWSTR::null(),
                WS_POPUP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(TTS_NOPREFIX | TTS_ALWAYSTIP),
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .ok()?;
            let mut tip = Tooltip { hwnd, owner, active: false, size: (0, 0) };
            let mut ti = tip.info(PWSTR::null());
            SendMessageW(hwnd, TTM_ADDTOOLW, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
            SendMessageW(hwnd, TTM_SETMAXTIPWIDTH, Some(WPARAM(0)), Some(LPARAM(600)));
            tip.active = false;
            Some(tip)
        }
    }

    fn info(&self, text: PWSTR) -> TTTOOLINFOW {
        TTTOOLINFOW {
            cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
            uFlags: TTF_TRACK | TTF_ABSOLUTE,
            hwnd: self.owner,
            uId: TIP_ID,
            rect: RECT::default(),
            hinst: Default::default(),
            lpszText: text,
            lParam: LPARAM(0),
            lpReserved: std::ptr::null_mut(),
        }
    }

    /// Shows `text` (lines separated by `\n`) near screen `(x, y)`.
    pub fn show(&mut self, text: &str, x: i32, y: i32) {
        let mut buf = wide(text);
        // SAFETY: `buf` lives for the duration of the calls; the control copies the text.
        unsafe {
            let mut ti = self.info(PWSTR(buf.as_mut_ptr()));
            SendMessageW(self.hwnd, TTM_UPDATETIPTEXTW, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
            // The control only lays the bubble out when it is activated (before that,
            // TTM_GETBUBBLESIZE answers with the size of an empty one): activate it where the
            // last known size puts it, then measure the window and move it to its real place.
            // Placed with the wrong size it ends up under the cursor and steals the mouse from the
            // strip, which hides it, gets the mouse back and shows it again: endless flicker.
            self.track_to(x, y);
            SendMessageW(self.hwnd, TTM_TRACKACTIVATE, Some(WPARAM(1)), Some(LPARAM(&mut ti as *mut _ as isize)));
            let mut r = RECT::default();
            if GetWindowRect(self.hwnd, &mut r).is_ok() {
                let size = (r.right - r.left, r.bottom - r.top);
                if size != self.size {
                    self.size = size;
                    self.track_to(x, y);
                }
            }
        }
        self.active = true;
    }

    /// Moves the bubble to where `tip_position` puts it for a cursor at screen `(x, y)`, given
    /// the last measured size.
    ///
    /// # Safety
    /// `self.hwnd` must be the live tooltip control.
    unsafe fn track_to(&self, x: i32, y: i32) {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (px, py) = if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let r = mi.rcMonitor;
            crate::tooltip::tip_position((x, y), self.size, (r.left, r.top, r.right, r.bottom))
        } else {
            (x, y)
        };
        let pos = ((py as u16 as u32) << 16 | (px as u16 as u32)) as isize;
        SendMessageW(self.hwnd, TTM_TRACKPOSITION, Some(WPARAM(0)), Some(LPARAM(pos)));
    }

    /// Changes the text of the visible tooltip without moving it.
    pub fn set_text(&mut self, text: &str) {
        if !self.active {
            return;
        }
        let mut buf = wide(text);
        // SAFETY: `buf` lives for the duration of the call; the control copies the text.
        unsafe {
            let mut ti = self.info(PWSTR(buf.as_mut_ptr()));
            SendMessageW(self.hwnd, TTM_UPDATETIPTEXTW, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
        }
    }

    pub fn hide(&mut self) {
        if !self.active {
            return;
        }
        // SAFETY: see show.
        unsafe {
            let mut ti = self.info(PWSTR::null());
            SendMessageW(self.hwnd, TTM_TRACKACTIVATE, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
        }
        self.active = false;
    }
}

impl Drop for Tooltip {
    fn drop(&mut self) {
        // SAFETY: we created the control ourselves.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::Reader;
    use std::cell::Cell;
    use std::time::Duration;
    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, PM_REMOVE};

    #[test]
    fn fast_and_slow_timers_never_coincide() {
        // Fast ticks: FAST_PHASE + k*FAST_INTERVAL; slow: j*SLOW_INTERVAL (j >= 1).
        let slow_period = SLOW_INTERVAL_MS as u64;
        let mut t = FAST_PHASE_MS as u64;
        while t < 10 * slow_period {
            assert_ne!(t % slow_period, 0, "they coincide at {t} ms");
            t += FAST_INTERVAL_MS as u64;
        }
        // And they stay far (>= 2 s) from every slow tick.
        let d = (FAST_PHASE_MS as u64) % (FAST_INTERVAL_MS as u64);
        assert!(d >= 2_000 && FAST_INTERVAL_MS as u64 - d >= 2_000);
    }

    #[derive(Default)]
    struct Probe {
        timers: Cell<u32>,
        slow: Cell<u32>,
        fast: Cell<u32>,
    }
    impl Handler for Probe {
        fn on_timer(&self, id: usize) {
            if id == TIMER_ANIM {
                self.timers.set(self.timers.get() + 1);
            }
        }
        fn on_message(&self, msg: u32) {
            if msg == WM_SLOW_DONE {
                self.slow.set(self.slow.get() + 1);
            } else if msg == WM_FAST_DONE {
                self.fast.set(self.fast.get() + 1);
            }
        }
    }

    fn message_window() -> HWND {
        create_message_window("DevicesStatusWidgetTestHost").expect("message window")
    }

    fn pump_until(mut done: impl FnMut() -> bool, timeout: Duration) {
        let t0 = std::time::Instant::now();
        let mut msg = MSG::default();
        while !done() && t0.elapsed() < timeout {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn mutex_is_unique_per_name() {
        let name = "DevicesStatusWidget_SingleInstance_Test";
        let first = acquire_single_instance(name);
        assert!(first.is_some());
        assert!(acquire_single_instance(name).is_none());
        drop(first);
        assert!(acquire_single_instance(name).is_some());
    }

    #[test]
    fn dpi_per_monitor_v2() {
        // May fail if the process already had a context (manifest): both outcomes are valid,
        // it only checks that it does not panic.
        let _ = set_dpi_aware();
    }

    #[test]
    fn timers_and_reader_notifications_reach_the_window_thread() {
        let probe = Rc::new(Probe::default());
        set_handler(probe.clone());
        let hwnd = message_window();
        set_timer(hwnd, TIMER_ANIM, ANIM_INTERVAL_MS);
        let slow = Reader::new("slow", || 5u32, |v| v.to_string(), post_notifier(hwnd, WM_SLOW_DONE));
        let fast = Reader::new("hyperx", || 6u32, |v| v.to_string(), post_notifier(hwnd, WM_FAST_DONE));
        assert!(slow.start());
        assert!(fast.start());
        pump_until(|| probe.timers.get() >= 3 && probe.slow.get() >= 1 && probe.fast.get() >= 1, Duration::from_secs(5));
        kill_timer(hwnd, TIMER_ANIM);
        assert!(probe.timers.get() >= 3, "timers: {}", probe.timers.get());
        assert_eq!(probe.slow.get(), 1);
        assert_eq!(probe.fast.get(), 1);
        assert_eq!(slow.take(), Some(5));
        assert_eq!(fast.take(), Some(6));
        assert!(slow.wait_idle(Duration::from_secs(1)));
        destroy_window(hwnd);
    }

    /// The tooltip must never sit under the cursor: there it takes the mouse away from the strip
    /// (WM_MOUSELEAVE), gets hidden, the strip gets the mouse back and shows it again, forever.
    #[test]
    fn tooltip_is_placed_clear_of_the_cursor() {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let hwnd = message_window();
        let mut tip = Tooltip::new(hwnd).expect("tooltip");
        // SAFETY: no pointers.
        let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let rect_of = |tip: &Tooltip| {
            let mut r = RECT::default();
            // SAFETY: pointer to a local struct.
            unsafe { GetWindowRect(tip.hwnd, &mut r) }.expect("tooltip rect");
            r
        };
        // Taskbar at the bottom (cursor in the lower half), then at the top. Shown twice each:
        // the first time the control has never been measured.
        for (cx, cy) in [(sw / 2, sh - 20), (sw / 2, sh - 20), (sw / 2, 20), (sw / 2, 20)] {
            tip.show("Mouse\n80 % · not charging\nRead 3 s ago", cx, cy);
            let r = rect_of(&tip);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            assert!(w > 40 && h > 30, "three lines of text: {w}x{h}");
            let above = r.bottom <= cy;
            let below = r.top > cy;
            assert_eq!(above, cy > sh / 2, "cursor ({cx},{cy}), tooltip {r:?}");
            assert!(above || below, "the tooltip covers the cursor ({cx},{cy}): {r:?}");
            assert!((r.left + w / 2 - cx).abs() <= 1, "centred on the cursor ({cx},{cy}): {r:?}");
            tip.hide();
        }
        drop(tip);
        destroy_window(hwnd);
    }

    #[test]
    fn tooltip_is_created_shown_and_hidden() {
        let hwnd = message_window();
        let mut tip = Tooltip::new(hwnd).expect("tooltip");
        tip.show("Mouse\n80 % · not charging\nRead 3 s ago", 500, 500);
        tip.hide();
        drop(tip);
        destroy_window(hwnd);
    }
}
