//! The device picker window (Win32): a modal window with a checkbox list of devices, used by
//! setup (install / update) and by "Choose devices…". Common controls v6 come from the manifest.
use std::cell::{Cell, RefCell};
use std::ptr::null_mut;

use dsw_core::i18n::{tr, Lang, Text};
use dsw_core::Reading;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, GetMonitorInfoW, MonitorFromWindow, HFONT, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_LISTVIEW_CLASSES, INITCOMMONCONTROLSEX, LIST_VIEW_ITEM_FLAGS, LIST_VIEW_ITEM_STATE_FLAGS,
    LVCF_TEXT, LVCF_WIDTH, LVCOLUMNW, LVIF_STATE, LVIF_TEXT, LVITEMW, LVM_GETITEMCOUNT,
    LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH, LVM_SETITEMSTATE, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMTEXTW,
    LVN_ITEMCHANGED, LVS_EX_CHECKBOXES, LVS_EX_FULLROWSELECT, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL,
    NMLISTVIEW, WC_LISTVIEWW,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetWindowLongPtrW,
    GetWindowRect, IsDialogMessageW, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CREATESTRUCTW, CW_USEDEFAULT,
    GWLP_USERDATA, IDC_ARROW, MSG, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_DPICHANGED,
    WM_NCCREATE, WM_NOTIFY, WM_SETFONT, WM_SETFOCUS, WM_TIMER, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_CLIPCHILDREN, WS_EX_CLIENTEDGE, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::picker::{PickerMode, PickerModel};

pub(crate) const CLASS: PCWSTR = w!("DevicesStatusWidgetPicker");
const ID_OK: i32 = 1;
const ID_CANCEL: i32 = 2;
const ID_AUTOSTART: i32 = 100;
const ID_LIST: i32 = 101;
const TIMER_POLL: usize = 1;
const POLL_MS: u32 = 500;

// Layout in 96-dpi pixels.
const CLIENT_W: i32 = 460;
const MARGIN: i32 = 12;
const BUTTON_W: i32 = 92;
const BUTTON_H: i32 = 28;
const GAP: i32 = 8;
const BATTERY_COL_W: i32 = 96;

pub struct PickerOptions {
    pub lang: Lang,
    pub mode: PickerMode,
    /// Some = show the "Start with Windows" checkbox with this initial value.
    pub autostart: Option<bool>,
    pub warning: Option<String>,
}

pub struct PickerOutcome {
    pub visible: Option<Vec<String>>,
    pub autostart: Option<bool>,
    /// The user changed at least one tick.
    pub changed: bool,
}

/// `74 %`, the localized "charging" (charging with no level) or the localized "off".
fn status_text(lang: Lang, percent: Option<u8>, charging: bool) -> String {
    match percent {
        Some(p) => format!("{p} %"),
        None if charging => tr(lang, Text::PickerCharging).to_string(),
        None => tr(lang, Text::PickerOff).to_string(),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn title_text(lang: Lang, mode: PickerMode) -> &'static str {
    match mode {
        PickerMode::Install | PickerMode::Update => tr(lang, Text::PickerTitleSetup),
        PickerMode::Choose => tr(lang, Text::PickerTitleChoose),
    }
}

fn main_button_text(lang: Lang, mode: PickerMode) -> &'static str {
    match mode {
        PickerMode::Install => tr(lang, Text::ButtonInstall),
        PickerMode::Update => tr(lang, Text::ButtonUpdate),
        PickerMode::Choose => tr(lang, Text::ButtonSave),
    }
}

struct State {
    lang: Lang,
    has_warning: bool,
    model: RefCell<PickerModel>,
    heading: Cell<HWND>,
    list: Cell<HWND>,
    hint: Cell<HWND>,
    warning: Cell<HWND>,
    autostart: Cell<HWND>,
    cancel: Cell<HWND>,
    ok: Cell<HWND>,
    font: Cell<HFONT>,
    dpi: Cell<u32>,
    /// True while the list is being refreshed: LVN_ITEMCHANGED must not touch the model.
    refreshing: Cell<bool>,
    closed: Cell<bool>,
    outcome: RefCell<Option<PickerOutcome>>,
}

fn scale(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

/// Modal: own message loop until closed; calls `poll` every 500 ms and applies Some(readings).
/// Returns None on Cancel or close.
pub fn run_picker(
    owner: Option<HWND>,
    opts: &PickerOptions,
    model: PickerModel,
    poll: &mut dyn FnMut() -> Option<Vec<Reading>>,
) -> Option<PickerOutcome> {
    // SAFETY: plain Win32 calls on windows created and destroyed here, on this thread. `state` is
    // owned by this function (leaked box, freed at the end) and reachable from the window
    // procedure only through the raw pointer stored in GWLP_USERDATA, which is cleared before the
    // box is freed. Everything uses shared `&State` only: mutable fields are `Cell`/`RefCell`, and
    // a `RefCell` borrow is never held across a Win32 call, because those can send messages
    // (WM_NOTIFY, WM_DESTROY...) straight back into the window procedure.
    unsafe {
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES,
        });
        let hinst = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(16 as _), // COLOR_BTNFACE + 1
            ..Default::default()
        };
        RegisterClassW(&wc); // already registered on later calls: fine

        let state = Box::into_raw(Box::new(State {
            lang: opts.lang,
            has_warning: opts.warning.is_some(),
            model: RefCell::new(model),
            heading: Cell::new(HWND(null_mut())),
            list: Cell::new(HWND(null_mut())),
            hint: Cell::new(HWND(null_mut())),
            warning: Cell::new(HWND(null_mut())),
            autostart: Cell::new(HWND(null_mut())),
            cancel: Cell::new(HWND(null_mut())),
            ok: Cell::new(HWND(null_mut())),
            font: Cell::new(HFONT(null_mut())),
            dpi: Cell::new(96),
            refreshing: Cell::new(false),
            closed: Cell::new(false),
            outcome: RefCell::new(None),
        }));
        // Controls need the options' text and autostart value: pass them through a second struct.
        let init = Init { state, opts };
        let title = wide(title_text(opts.lang, opts.mode));
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            PCWSTR(title.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            scale(CLIENT_W, 96),
            scale(300, 96),
            owner,
            None,
            Some(hinst.into()),
            Some(&init as *const Init as *const _),
        );
        let hwnd = match hwnd {
            Ok(h) => h,
            Err(_) => {
                drop(Box::from_raw(state));
                return None;
            }
        };

        // Size for the monitor's DPI, centre on the owner (or the monitor), then show.
        let state_ref: &State = &*state;
        apply_dpi(hwnd, state_ref, GetDpiForWindow(hwnd), None);
        center(hwnd, owner);
        let owner = owner.filter(|o| !o.0.is_null());
        if let Some(o) = owner {
            let _ = EnableWindow(o, false);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(state_ref.list.get()));
        SetTimer(Some(hwnd), TIMER_POLL, POLL_MS, None);

        let mut msg = MSG::default();
        let mut quit_code: Option<i32> = None;
        while !state_ref.closed.get() {
            let r = GetMessageW(&mut msg, None, 0, 0).0;
            if r == 0 {
                // A real WM_QUIT (the app is shutting down): close and pass it on.
                quit_code = Some(msg.wParam.0 as i32);
                close(hwnd, state_ref, owner);
                continue;
            }
            if r < 0 {
                close(hwnd, state_ref, owner);
                break;
            }
            if msg.message == WM_TIMER && msg.hwnd == hwnd && msg.wParam.0 == TIMER_POLL {
                if let Some(readings) = poll() {
                    if !state_ref.closed.get() {
                        state_ref.model.borrow_mut().update(&readings);
                        refresh_list(state_ref);
                    }
                }
                continue;
            }
            if IsDialogMessageW(hwnd, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = KillTimer(Some(hwnd), TIMER_POLL);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let state = Box::from_raw(state);
        if !state.font.get().0.is_null() {
            let _ = DeleteObject(HGDIOBJ(state.font.get().0));
        }
        if let Some(code) = quit_code {
            PostQuitMessage(code);
        }
        state.outcome.take()
    }
}

struct Init<'a> {
    state: *mut State,
    opts: &'a PickerOptions,
}

/// Re-enables the owner and destroys the window (the loop ends on `closed`).
///
/// # Safety
/// `hwnd` is the picker window, on its own thread.
unsafe fn close(hwnd: HWND, state: &State, owner: Option<HWND>) {
    if let Some(o) = owner {
        let _ = EnableWindow(o, true);
    }
    let _ = DestroyWindow(hwnd); // WM_DESTROY also sets `closed`
    state.closed.set(true);
}

/// The owner is stored on the window to find it again from the window procedure.
fn owner_of(hwnd: HWND) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_OWNER};
    // SAFETY: plain query.
    unsafe { GetWindow(hwnd, GW_OWNER).ok().filter(|o| !o.0.is_null()) }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        let init = &*(cs.lpCreateParams as *const Init);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, init.state as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        let init = &*(cs.lpCreateParams as *const Init);
        create_controls(hwnd, &*init.state, init.opts);
        return LRESULT(0);
    }
    if state_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    // Shared reference only: this procedure is re-entered by messages sent from inside our own
    // Win32 calls, so no `&mut State` may exist.
    let state = &*state_ptr;
    match msg {
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            match id {
                ID_OK => {
                    let autostart = if state.autostart.get().0.is_null() {
                        None
                    } else {
                        Some(SendMessageW(state.autostart.get(), BM_GETCHECK, None, None).0 == 1)
                    };
                    let (visible, changed) = {
                        let model = state.model.borrow();
                        (model.result(), model.changed())
                    };
                    *state.outcome.borrow_mut() = Some(PickerOutcome { visible, autostart, changed });
                    close(hwnd, state, owner_of(hwnd));
                }
                ID_CANCEL => close(hwnd, state, owner_of(hwnd)),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            close(hwnd, state, owner_of(hwnd));
            LRESULT(0)
        }
        WM_NOTIFY => {
            let hdr = &*(lparam.0 as *const windows::Win32::UI::Controls::NMHDR);
            if hdr.idFrom == ID_LIST as usize && hdr.code == LVN_ITEMCHANGED && !state.refreshing.get() {
                let nm = &*(lparam.0 as *const NMLISTVIEW);
                let changed_state = nm.uChanged.0 & LVIF_STATE.0 != 0;
                const IMAGE_MASK: u32 = 0xF000;
                if changed_state && nm.iItem >= 0 && (nm.uNewState ^ nm.uOldState) & IMAGE_MASK != 0 {
                    // State image 2 = ticked, 1 = unticked.
                    let checked = (nm.uNewState & IMAGE_MASK) >> 12 == 2;
                    state.model.borrow_mut().set_checked(nm.iItem as usize, checked);
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let suggested = &*(lparam.0 as *const RECT);
            let dpi = (wparam.0 & 0xFFFF) as u32;
            apply_dpi(hwnd, state, dpi, Some(*suggested));
            LRESULT(0)
        }
        WM_SETFOCUS => {
            if !state.list.get().0.is_null() {
                let _ = SetFocus(Some(state.list.get()));
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            state.closed.set(true);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn child(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: u32,
    ex: u32,
    id: i32,
) -> HWND {
    let text = wide(text);
    CreateWindowExW(
        WINDOW_EX_STYLE(ex),
        class,
        PCWSTR(text.as_ptr()),
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
        0,
        0,
        10,
        10,
        Some(parent),
        Some(windows::Win32::UI::WindowsAndMessaging::HMENU(id as usize as _)),
        GetModuleHandleW(None).ok().map(Into::into),
        None,
    )
    .unwrap_or_default()
}

/// SS_NOPREFIX: an `&` in a text shows literally.
const SS_NOPREFIX: u32 = 0x80;

unsafe fn create_controls(hwnd: HWND, state: &State, opts: &PickerOptions) {
    let lang = opts.lang;
    state.heading.set(child(hwnd, w!("STATIC"), tr(lang, Text::PickerHeading), SS_NOPREFIX, 0, -1));
    let list = child(
        hwnd,
        WC_LISTVIEWW,
        "",
        LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS | WS_TABSTOP.0 | WS_BORDER.0,
        WS_EX_CLIENTEDGE.0,
        ID_LIST,
    );
    state.list.set(list);
    SendMessageW(
        list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        Some(WPARAM(0)),
        Some(LPARAM((LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT) as isize)),
    );
    for (i, text) in [tr(lang, Text::PickerColumnDevice), tr(lang, Text::PickerColumnBattery)].iter().enumerate() {
        let mut t = wide(text);
        let col = LVCOLUMNW { mask: LVCF_TEXT | LVCF_WIDTH, cx: 100, pszText: PWSTR(t.as_mut_ptr()), ..Default::default() };
        SendMessageW(list, LVM_INSERTCOLUMNW, Some(WPARAM(i)), Some(LPARAM(&col as *const _ as isize)));
    }
    state.hint.set(child(hwnd, w!("STATIC"), "", SS_NOPREFIX, 0, -1));
    if let Some(warning) = &opts.warning {
        state.warning.set(child(hwnd, w!("STATIC"), warning, SS_NOPREFIX, 0, -1));
    }
    if let Some(initial) = opts.autostart {
        let cb = child(
            hwnd,
            w!("BUTTON"),
            tr(lang, Text::MenuStartWithWindows),
            BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0,
            0,
            ID_AUTOSTART,
        );
        state.autostart.set(cb);
        SendMessageW(cb, BM_SETCHECK, Some(WPARAM(initial as usize)), None);
    }
    state.cancel.set(child(
        hwnd,
        w!("BUTTON"),
        tr(lang, Text::ButtonCancel),
        BS_PUSHBUTTON as u32 | WS_TABSTOP.0,
        0,
        ID_CANCEL,
    ));
    state.ok.set(child(
        hwnd,
        w!("BUTTON"),
        main_button_text(lang, opts.mode),
        BS_DEFPUSHBUTTON as u32 | WS_TABSTOP.0,
        0,
        ID_OK,
    ));
    refresh_list(state);
}

/// Adds the rows the list does not have yet, updates names and status of the others. Never
/// changes ticks of existing rows or the order.
unsafe fn refresh_list(state: &State) {
    // Snapshot: no RefCell borrow is held across the SendMessageW calls below.
    let rows = state.model.borrow().rows().to_vec();
    state.refreshing.set(true);
    let list = state.list.get();
    let count = SendMessageW(list, LVM_GETITEMCOUNT, None, None).0 as usize;
    for (i, row) in rows.iter().enumerate() {
        let mut name = wide(&row.name);
        let mut status = wide(&status_text(state.lang, row.percent, row.charging));
        if i >= count {
            let image = if row.checked { 2u32 } else { 1u32 };
            let item = LVITEMW {
                mask: LIST_VIEW_ITEM_FLAGS(LVIF_TEXT.0 | LVIF_STATE.0),
                iItem: i as i32,
                state: LIST_VIEW_ITEM_STATE_FLAGS(image << 12),
                stateMask: LIST_VIEW_ITEM_STATE_FLAGS(0xF000),
                pszText: PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(list, LVM_INSERTITEMW, None, Some(LPARAM(&item as *const _ as isize)));
            // The ListView resets the state image on insert: set the tick explicitly.
            let tick = LVITEMW {
                stateMask: LIST_VIEW_ITEM_STATE_FLAGS(0xF000),
                state: LIST_VIEW_ITEM_STATE_FLAGS(image << 12),
                ..Default::default()
            };
            SendMessageW(list, LVM_SETITEMSTATE, Some(WPARAM(i)), Some(LPARAM(&tick as *const _ as isize)));
            if i == 0 {
                // First item gets the keyboard focus, so Space ticks it.
                let focus = LVITEMW {
                    stateMask: LIST_VIEW_ITEM_STATE_FLAGS(3), // LVIS_FOCUSED | LVIS_SELECTED
                    state: LIST_VIEW_ITEM_STATE_FLAGS(3),
                    ..Default::default()
                };
                SendMessageW(list, LVM_SETITEMSTATE, Some(WPARAM(0)), Some(LPARAM(&focus as *const _ as isize)));
            }
        } else {
            set_subitem(list, i, 0, &mut name);
        }
        set_subitem(list, i, 1, &mut status);
    }
    state.refreshing.set(false);
    let hint = if rows.is_empty() { Text::PickerEmpty } else { Text::PickerHint };
    let hint = wide(tr(state.lang, hint));
    let _ = SetWindowTextW(state.hint.get(), PCWSTR(hint.as_ptr()));
}

unsafe fn set_subitem(list: HWND, item: usize, sub: i32, text: &mut Vec<u16>) {
    let li = LVITEMW { iSubItem: sub, pszText: PWSTR(text.as_mut_ptr()), ..Default::default() };
    SendMessageW(list, LVM_SETITEMTEXTW, Some(WPARAM(item)), Some(LPARAM(&li as *const _ as isize)));
}

/// New DPI: font, window size and control layout. `suggested` is the rectangle Windows proposes
/// on WM_DPICHANGED; None for the first sizing.
unsafe fn apply_dpi(hwnd: HWND, state: &State, dpi: u32, suggested: Option<RECT>) {
    state.dpi.set(dpi.max(96));
    let dpi = state.dpi.get();

    // System message font at this DPI.
    let mut ncm = NONCLIENTMETRICSW { cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
    if SystemParametersInfoForDpi(
        SPI_GETNONCLIENTMETRICS.0,
        ncm.cbSize,
        Some(&mut ncm as *mut _ as *mut _),
        0,
        dpi,
    )
    .is_ok()
    {
        let new_font = CreateFontIndirectW(&ncm.lfMessageFont);
        for h in [&state.heading, &state.list, &state.hint, &state.warning, &state.autostart, &state.cancel, &state.ok].map(|c| c.get()) {
            if !h.0.is_null() {
                SendMessageW(h, WM_SETFONT, Some(WPARAM(new_font.0 as usize)), Some(LPARAM(1)));
            }
        }
        if !state.font.get().0.is_null() {
            let _ = DeleteObject(HGDIOBJ(state.font.get().0));
        }
        state.font.set(new_font);
    }

    let total_h = layout(hwnd, state);
    let mut r = RECT { left: 0, top: 0, right: scale(CLIENT_W, dpi), bottom: total_h };
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
    let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
    let (x, y) = match suggested {
        Some(s) => (s.left, s.top),
        None => (0, 0),
    };
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
    if suggested.is_none() {
        flags |= SWP_NOMOVE; // first sizing: the window is centred afterwards
    }
    let _ = SetWindowPos(hwnd, None, x, y, r.right - r.left, r.bottom - r.top, flags);
    layout(hwnd, state);
}

/// Places the controls for the current DPI; returns the client height needed (device pixels).
unsafe fn layout(hwnd: HWND, state: &State) -> i32 {
    let _ = hwnd;
    let dpi = state.dpi.get();
    let s = |v: i32| scale(v, dpi);
    let inner_w = CLIENT_W - 2 * MARGIN;
    let mut y = MARGIN;
    let place = |h: HWND, x: i32, y: i32, w: i32, hh: i32| {
        if !h.0.is_null() {
            let _ = SetWindowPos(h, None, s(x), s(y), s(w), s(hh), SWP_NOZORDER | SWP_NOACTIVATE);
        }
    };
    place(state.heading.get(), MARGIN, y, inner_w, 20);
    y += 24;
    place(state.list.get(), MARGIN, y, inner_w, 190);
    y += 190 + 8;
    place(state.hint.get(), MARGIN, y, inner_w, 36);
    y += 40;
    if state.has_warning {
        place(state.warning.get(), MARGIN, y, inner_w, 36);
        y += 40;
    }
    if !state.autostart.get().0.is_null() {
        place(state.autostart.get(), MARGIN, y, inner_w, 22);
        y += 28;
    }
    y += 4;
    place(state.ok.get(), CLIENT_W - MARGIN - BUTTON_W, y, BUTTON_W, BUTTON_H);
    place(state.cancel.get(), CLIENT_W - MARGIN - 2 * BUTTON_W - GAP, y, BUTTON_W, BUTTON_H);
    y += BUTTON_H + MARGIN;

    // Columns: battery fixed, device takes the rest (minus the vertical scrollbar).
    let list_inner = s(inner_w) - 4 - scale(20, dpi);
    let battery = s(BATTERY_COL_W);
    SendMessageW(state.list.get(), LVM_SETCOLUMNWIDTH, Some(WPARAM(0)), Some(LPARAM((list_inner - battery) as isize)));
    SendMessageW(state.list.get(), LVM_SETCOLUMNWIDTH, Some(WPARAM(1)), Some(LPARAM(battery as isize)));
    s(y)
}

/// Centres the window over the owner, or over its monitor's work area.
unsafe fn center(hwnd: HWND, owner: Option<HWND>) {
    let mut me = RECT::default();
    if GetWindowRect(hwnd, &mut me).is_err() {
        return;
    }
    let (w, h) = (me.right - me.left, me.bottom - me.top);
    let mut area = RECT::default();
    let owner_ok = owner.map(|o| GetWindowRect(o, &mut area).is_ok()).unwrap_or(false) && area.right > area.left;
    if !owner_ok {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            area = mi.rcWork;
        } else {
            return;
        }
    }
    let x = area.left + (area.right - area.left - w) / 2;
    let y = area.top + (area.bottom - area.top - h) / 2;
    let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

    #[test]
    fn status_text_shows_percent_or_off() {
        assert_eq!(status_text(Lang::En, Some(74), false), "74 %");
        assert_eq!(status_text(Lang::Es, None, false), tr(Lang::Es, Text::PickerOff));
        assert_eq!(status_text(Lang::En, None, true), "charging");
        assert_eq!(status_text(Lang::Es, None, true), tr(Lang::Es, Text::PickerCharging));
    }

    #[test]
    fn picker_window_opens_and_cancels() {
        let opts = PickerOptions { lang: Lang::En, mode: PickerMode::Choose, autostart: Some(false), warning: None };
        let mut calls = 0;
        let mut poll = || {
            calls += 1;
            if calls == 1 {
                let title = wide(tr(Lang::En, Text::PickerTitleChoose));
                // SAFETY: `title` outlives the call.
                unsafe {
                    let hwnd = FindWindowW(CLASS, PCWSTR(title.as_ptr())).expect("picker window must exist");
                    PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
                }
            }
            None
        };
        let out = run_picker(None, &opts, PickerModel::new(None), &mut poll);
        assert!(out.is_none());
        assert_eq!(calls, 1);
    }

    #[test]
    fn picker_window_ok_returns_ticked_ids() {
        let opts = PickerOptions { lang: Lang::En, mode: PickerMode::Install, autostart: Some(true), warning: Some("w".into()) };
        let model = PickerModel::new(Some(vec![("a".into(), "A".into()), ("b".into(), "B".into())]));
        let mut poll = || {
            let title = wide(tr(Lang::En, Text::PickerTitleSetup));
            // SAFETY: `title` outlives the call.
            unsafe {
                let hwnd = FindWindowW(CLASS, PCWSTR(title.as_ptr())).expect("picker window must exist");
                PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(ID_OK as usize), LPARAM(0)).unwrap();
            }
            None
        };
        let out = run_picker(None, &opts, model, &mut poll).expect("OK returns an outcome");
        assert_eq!(out.autostart, Some(true));
        assert_eq!(out.visible, Some(vec!["a".to_string(), "b".to_string()]));
    }

    /// Finds the picker's ListView and returns (window, list).
    unsafe fn find_list(title: Text) -> (HWND, HWND) {
        use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
        let title = wide(tr(Lang::En, title));
        let hwnd = FindWindowW(CLASS, PCWSTR(title.as_ptr())).expect("picker window must exist");
        let list = FindWindowExW(Some(hwnd), None, w!("SysListView32"), PCWSTR::null()).expect("list must exist");
        (hwnd, list)
    }

    fn reading(id: &str, percent: u8) -> Reading {
        let mut r = Reading::off(id, id.to_uppercase(), dsw_core::Kind::Other);
        r.percent = Some(percent);
        r.connected = true;
        r
    }

    #[test]
    fn a_tick_reaches_the_model_and_survives_a_refresh() {
        use windows::Win32::UI::Controls::{LVM_GETITEMSTATE, LVM_SETITEMSTATE};
        let opts = PickerOptions { lang: Lang::En, mode: PickerMode::Choose, autostart: None, warning: Some("a & b".into()) };
        let mut call = 0;
        let mut seen: Vec<bool> = Vec::new();
        let mut poll = || {
            call += 1;
            // SAFETY: plain messages to the picker's own controls; the item structs outlive the calls.
            unsafe {
                let (hwnd, list) = find_list(Text::PickerTitleChoose);
                match call {
                    1 => Some(vec![reading("a", 50)]), // row 0 appears, auto-ticked
                    2 => {
                        // The user unticks row 0: the real LVN_ITEMCHANGED path.
                        let item = LVITEMW {
                            stateMask: LIST_VIEW_ITEM_STATE_FLAGS(0xF000),
                            state: LIST_VIEW_ITEM_STATE_FLAGS(1 << 12),
                            ..Default::default()
                        };
                        SendMessageW(list, LVM_SETITEMSTATE, Some(WPARAM(0)), Some(LPARAM(&item as *const _ as isize)));
                        Some(vec![reading("a", 40), reading("b", 30)]) // refresh with a new row
                    }
                    _ => {
                        let count = SendMessageW(list, LVM_GETITEMCOUNT, None, None).0 as usize;
                        for i in 0..count {
                            let st = SendMessageW(list, LVM_GETITEMSTATE, Some(WPARAM(i)), Some(LPARAM(0xF000))).0 as u32;
                            seen.push((st >> 12) & 0xF == 2);
                        }
                        PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(ID_OK as usize), LPARAM(0)).unwrap();
                        None
                    }
                }
            }
        };
        let out = run_picker(None, &opts, PickerModel::new(None), &mut poll).expect("OK returns an outcome");
        // The list shows what the model holds: row 0 unticked by the user, new row b auto-ticked.
        assert_eq!(seen, vec![false, true]);
        assert_eq!(out.visible, Some(vec!["b".to_string()]));
    }
}
