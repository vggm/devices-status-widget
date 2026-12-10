//! Placement of the strip on the taskbar.
//!
//! All coordinates are in PHYSICAL screen PIXELS.

/// Rectangle in pixels (like Windows' `RECT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Rect { left, top, right, bottom }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskbarInfo {
    /// Taskbar rect (physical px).
    pub rect: Rect,
    pub aligned_left: bool,
    /// Left x of the tray area (physical px).
    pub tray_left: Option<i32>,
    pub autohide: bool,
    /// Rect of the taskbar's monitor (only filled in with auto-hide).
    pub monitor: Option<Rect>,
}

impl TaskbarInfo {
    /// Taskbar without auto-hide or monitor (the Python defaults).
    pub const fn new(rect: Rect, aligned_left: bool, tray_left: Option<i32>) -> Self {
        TaskbarInfo { rect, aligned_left, tray_left, autohide: false, monitor: None }
    }
}

/// Default margin between the strip and the edge/tray.
pub const DEFAULT_MARGIN: i32 = 12;

/// Horizontal extent `[left, right)` (physical px, screen) of a button drawn on the taskbar.
pub type Span = (i32, i32);

/// Fixed spot used when the taskbar's buttons are unknown: the left corner of a centered
/// taskbar, or just left of the tray.
fn fixed_x(info: &TaskbarInfo, width: i32, margin: i32) -> i32 {
    let Rect { left, right, .. } = info.rect;
    if !info.aligned_left {
        left + margin
    } else if let Some(tray) = info.tray_left {
        tray - margin - width
    } else {
        right - 260 - width
    }
}

/// x of the strip: the first spot, at least `margin` away from every button in `buttons`.
/// Centered taskbar: from the left corner rightwards (past the Widgets button, or the Start
/// button of Windows 10); left-aligned: from the tray leftwards (past a Widgets button next to
/// the tray). With no free spot, or no buttons known, the fixed spot.
pub fn free_x(info: &TaskbarInfo, width: i32, margin: i32, buttons: &[Span]) -> i32 {
    let fixed = fixed_x(info, width, margin);
    let Rect { left, top, right, bottom } = info.rect;
    if buttons.is_empty() || bottom - top > right - left {
        return fixed; // nothing known, or a vertical taskbar (not supported)
    }
    let limit = info.tray_left.unwrap_or(right);
    let fits = |x: i32| {
        x >= left
            && x + width + margin <= limit
            && !buttons.iter().any(|&(l, r)| l < x + width + margin && r > x - margin)
    };
    let mut candidates = vec![fixed];
    if info.aligned_left {
        let mut lefts: Vec<i32> = buttons.iter().map(|b| b.0).collect();
        lefts.sort_unstable_by(|a, b| b.cmp(a));
        candidates.extend(lefts.into_iter().map(|l| l - margin - width));
    } else {
        let mut rights: Vec<i32> = buttons.iter().map(|b| b.1).collect();
        rights.sort_unstable();
        candidates.extend(rights.into_iter().map(|r| r + margin));
    }
    candidates.into_iter().find(|&x| fits(x)).unwrap_or(fixed)
}

/// Top-left corner (physical px) of the widget of size `size` (width, height), avoiding
/// `buttons` (see [`free_x`]).
pub fn compute_origin(info: &TaskbarInfo, size: (i32, i32), margin: i32, buttons: &[Span]) -> (i32, i32) {
    let Rect { top, bottom, .. } = info.rect;
    let (width, height) = size;
    let x = free_x(info, width, margin, buttons);
    // div_euclid = floor integer division, like Python's `//`.
    let mut y = top + ((bottom - top) - height).div_euclid(2);
    if info.autohide {
        if let Some(m) = info.monitor {
            // Hidden taskbar: its rect is almost off-screen; keep the strip inside the monitor.
            y = y.min(m.bottom - height).max(m.top);
        }
    }
    (x, y)
}

/// Origin inside the taskbar window (for the strip embedded as its child).
/// The auto-hide adjustment is ignored: the child moves with the taskbar by itself.
pub fn client_origin(info: &TaskbarInfo, size: (i32, i32), margin: i32, buttons: &[Span]) -> (i32, i32) {
    let shown = TaskbarInfo { autohide: false, ..*info };
    let (x, y) = compute_origin(&shown, size, margin, buttons);
    (x - info.rect.left, y - info.rect.top)
}

/// Interprets `SystemUsesLightTheme`; without the value, Windows uses a dark taskbar.
pub fn light_from_value(value: Option<u32>) -> bool {
    value == Some(1)
}

/// `TaskbarAl == 0` means left-aligned; absent = centered.
pub fn aligned_left_from_value(value: Option<u32>) -> bool {
    value == Some(0)
}

#[cfg(windows)]
mod sys {
    use super::*;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows::Win32::UI::HiDpi::{
        GetDpiForWindow, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, GetWindowRect};

    /// Puts the thread in per-monitor v2 DPI awareness and restores the previous context on drop.
    struct DpiGuard(DPI_AWARENESS_CONTEXT);
    impl DpiGuard {
        fn new() -> Self {
            // SAFETY: simple call with no pointers.
            DpiGuard(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
        }
    }
    impl Drop for DpiGuard {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                // SAFETY: restores the context returned by the earlier call itself.
                unsafe { SetThreadDpiAwarenessContext(self.0) };
            }
        }
    }

    fn tray_hwnd() -> Option<HWND> {
        // SAFETY: null-terminated string literals.
        let h = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()?;
        (!h.0.is_null()).then_some(h)
    }

    fn window_rect(hwnd: HWND) -> Option<Rect> {
        let mut r = RECT::default();
        // SAFETY: r is a valid RECT on the stack.
        unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
        Some(Rect::new(r.left, r.top, r.right, r.bottom))
    }

    fn read_dword(subkey: PCWSTR, name: PCWSTR) -> Option<u32> {
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: data/size point to valid local memory of the stated size.
        let err = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey,
                name,
                RRF_RT_REG_DWORD,
                None,
                Some(&mut data as *mut u32 as *mut core::ffi::c_void),
                Some(&mut size),
            )
        };
        err.is_ok().then_some(data)
    }

    fn autohide() -> bool {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        // SAFETY: abd initialized with its size.
        let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) } as u32;
        state & ABS_AUTOHIDE != 0
    }

    fn monitor_rect(hwnd: HWND) -> Option<Rect> {
        // SAFETY: valid hwnd; with NEAREST there is always a monitor.
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: mi has the correct cbSize.
        if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            return None;
        }
        let r = mi.rcMonitor;
        Some(Rect::new(r.left, r.top, r.right, r.bottom))
    }

    /// Rect (physical px) of Shell_TrayWnd, alignment and left x of TrayNotifyWnd.
    /// Returns `None` if there is no taskbar.
    pub fn taskbar_info() -> Option<TaskbarInfo> {
        let _dpi = DpiGuard::new();
        let tb = tray_hwnd()?;
        let rect = window_rect(tb)?;
        // SAFETY: tb is an HWND obtained a moment ago; string literals.
        let tray = unsafe { FindWindowExW(Some(tb), None, w!("TrayNotifyWnd"), PCWSTR::null()) }.ok();
        let tray_left = tray
            .and_then(window_rect)
            .map(|r| r.left)
            .filter(|l| rect.left <= *l && *l < rect.right);
        let autohide = autohide();
        let aligned = aligned_left_from_value(read_dword(
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
            w!("TaskbarAl"),
        ));
        Some(TaskbarInfo {
            rect,
            aligned_left: aligned,
            tray_left,
            autohide,
            monitor: if autohide { monitor_rect(tb) } else { None },
        })
    }

    /// The taskbar follows the "Windows mode" (SystemUsesLightTheme), not the apps' one.
    pub fn taskbar_is_light() -> bool {
        light_from_value(read_dword(
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
        ))
    }

    /// Horizontal extents (physical px, screen) of the buttons drawn on the taskbar (Start,
    /// Widgets, Search, app icons, tray icons…), read with UI Automation. `None` if they cannot
    /// be read. It talks to Explorer and takes tens of ms: call it on a worker thread, never on
    /// the thread that owns the strip (a child of the taskbar).
    pub fn taskbar_buttons() -> Option<Vec<Span>> {
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
        };
        use windows::Win32::UI::Accessibility::{
            CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_BoundingRectanglePropertyId,
            UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
        };

        let _dpi = DpiGuard::new();
        let tb = tray_hwnd()?;
        // SAFETY: COM is initialized for this thread and uninitialized below, after every COM
        // object created in `read` has been dropped.
        unsafe {
            if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                return None;
            }
            let read = || -> windows::core::Result<Vec<Span>> {
                let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
                let root = uia.ElementFromHandle(tb)?;
                let cond = uia.CreateTrueCondition()?;
                // Type and rectangle of every element in the same cross-process call; only
                // buttons are kept (containers such as the task band span the whole bar).
                let cache = uia.CreateCacheRequest()?;
                cache.AddProperty(UIA_ControlTypePropertyId)?;
                cache.AddProperty(UIA_BoundingRectanglePropertyId)?;
                let found = root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache)?;
                let mut spans = Vec::new();
                for i in 0..found.Length()? {
                    let e = found.GetElement(i)?;
                    if e.CachedControlType()? != UIA_ButtonControlTypeId {
                        continue;
                    }
                    let r = e.CachedBoundingRectangle()?;
                    if r.right > r.left && r.bottom > r.top {
                        spans.push((r.left, r.right));
                    }
                }
                Ok(spans)
            };
            let result = read().ok();
            CoUninitialize();
            result
        }
    }

    /// DPI of the `Shell_TrayWnd` window (96 = 100 %). Without a taskbar, 96.
    pub fn taskbar_dpi() -> u32 {
        // GetDpiForWindow depends on the window (the taskbar), not the thread: no DpiGuard.
        let Some(tb) = tray_hwnd() else { return 96 };
        // SAFETY: valid HWND.
        match unsafe { GetDpiForWindow(tb) } {
            0 => 96,
            d => d,
        }
    }
}

#[cfg(windows)]
pub use sys::{taskbar_buttons, taskbar_dpi, taskbar_info, taskbar_is_light};

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: Rect = Rect::new(0, 1392, 2560, 1440);
    const M: i32 = DEFAULT_MARGIN;

    #[test]
    fn centered() {
        let i = TaskbarInfo::new(BAR, false, Some(2200));
        assert_eq!(compute_origin(&i, (170, 28), M, &[]), (12, 1402));
    }

    #[test]
    fn left_with_tray() {
        let i = TaskbarInfo::new(BAR, true, Some(2200));
        assert_eq!(compute_origin(&i, (170, 28), M, &[]), (2018, 1402));
    }

    #[test]
    fn left_without_tray() {
        let i = TaskbarInfo::new(BAR, true, None);
        assert_eq!(compute_origin(&i, (170, 28), M, &[]), (2130, 1402));
    }

    #[test]
    fn autohide_taskbar_keeps_strip_inside_monitor() {
        let mon = Some(Rect::new(0, 0, 1920, 1080));
        let info = TaskbarInfo {
            rect: Rect::new(0, 1078, 1920, 1126),
            aligned_left: false,
            tray_left: Some(1700),
            autohide: true,
            monitor: mon,
        };
        let (x, y) = compute_origin(&info, (200, 32), M, &[]);
        assert!(y == 1080 - 32 && x == 12);
        let shown = TaskbarInfo { rect: Rect::new(0, 1032, 1920, 1080), ..info };
        assert_eq!(compute_origin(&shown, (200, 32), M, &[]).1, 1032 + (48 - 32) / 2);
    }

    #[test]
    fn client_origin_is_relative_to_taskbar() {
        let info = TaskbarInfo::new(BAR, false, None);
        assert_eq!(client_origin(&info, (170, 28), M, &[]), (12, 10));
        let left = TaskbarInfo::new(BAR, true, Some(2200));
        assert_eq!(client_origin(&left, (170, 28), M, &[]), (2018, 10));
    }

    #[test]
    fn client_origin_ignores_autohide_clamp() {
        let hidden = TaskbarInfo {
            rect: Rect::new(0, 1438, 2560, 1486),
            aligned_left: false,
            tray_left: None,
            autohide: true,
            monitor: Some(Rect::new(0, 0, 2560, 1440)),
        };
        assert_eq!(client_origin(&hidden, (170, 28), M, &[]), (12, 10));
    }

    /// The strip in these tests: 170 px wide.
    const W: i32 = 170;

    #[test]
    fn centered_skips_widgets_button() {
        let i = TaskbarInfo::new(BAR, false, Some(2314));
        // Weather/Widgets at the left corner; the centered icons start at 884.
        let buttons = [(0, 200), (884, 929), (929, 973), (2314, 2346)];
        assert_eq!(free_x(&i, W, M, &buttons), 212);
        // Without it, the corner is free.
        assert_eq!(free_x(&i, W, M, &buttons[1..]), 12);
    }

    #[test]
    fn centered_skips_windows10_start_button_and_icons() {
        // Windows 10 has no TaskbarAl: it reads as centered. Start, search and icons on the left.
        let i = TaskbarInfo::new(BAR, false, Some(2200));
        let buttons = [(0, 48), (48, 400), (400, 444), (444, 488)];
        assert_eq!(free_x(&i, W, M, &buttons), 500);
    }

    #[test]
    fn left_aligned_skips_widgets_next_to_tray() {
        let i = TaskbarInfo::new(BAR, true, Some(2200));
        let buttons = [(0, 45), (45, 89), (2000, 2190)];
        assert_eq!(free_x(&i, W, M, &buttons), 2000 - M - W);
        assert_eq!(free_x(&i, W, M, &buttons[..2]), 2200 - M - W);
    }

    #[test]
    fn no_free_spot_or_no_buttons_keeps_fixed_spot() {
        let i = TaskbarInfo::new(BAR, false, Some(2200));
        assert_eq!(free_x(&i, W, M, &[]), 12);
        // Buttons every 100 px all the way: nothing fits.
        let full: Vec<Span> = (0..22).map(|k| (k * 100, k * 100 + 90)).collect();
        assert_eq!(free_x(&i, W, M, &full), 12);
        // A gap too narrow for the strip is skipped.
        let narrow = [(0, 100), (250, 300)];
        assert_eq!(free_x(&i, W, M, &narrow), 312);
    }

    #[test]
    fn vertical_taskbar_keeps_fixed_spot() {
        let vertical = TaskbarInfo::new(Rect::new(0, 0, 62, 1440), false, None);
        assert_eq!(free_x(&vertical, W, M, &[(0, 62)]), 12);
    }

    #[test]
    fn client_origin_uses_buttons() {
        let i = TaskbarInfo::new(BAR, false, Some(2314));
        assert_eq!(client_origin(&i, (W, 28), M, &[(0, 200)]), (212, 10));
    }

    #[test]
    fn taskbar_is_light_reads_system_theme() {
        assert!(light_from_value(Some(1)));
        assert!(!light_from_value(Some(0)));
        assert!(!light_from_value(None)); // without the value, Windows uses a dark taskbar
    }

    #[test]
    fn alignment_value() {
        assert!(aligned_left_from_value(Some(0)));
        assert!(!aligned_left_from_value(Some(1)));
        assert!(!aligned_left_from_value(None)); // absent = centered
    }
}
