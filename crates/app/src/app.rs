//! The application: state, timers, readers, menu and tooltip handling, and `run()` (startup and
//! shutdown). Everything view-related goes through `crate::view`.
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use dsw_core::i18n::{tr, Lang, Language, Text};
use dsw_core::Reading;
use dsw_hyperx::{HyperxState, SystemHid};
use dsw_logitech::{listen_events, LogitechState, SystemClock, LISTEN_RETRY};
use dsw_shell::placement::{self, Span, DEFAULT_MARGIN};
use dsw_shell::window;
use dsw_system::autostart::{self, APP_NAME};
use dsw_system::config::{default_path, load_config, migrate_legacy_default, save_config, Config};
use dsw_system::{install, os_lang, reg, shortcut};
use windows::core::HSTRING;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, MessageBoxW, SetForegroundWindow, MB_ICONERROR, MB_OK, MB_SETFOREGROUND};

use crate::host::{self, Handler, SingleInstance};
use crate::menu::{self, MenuChoice};
use crate::picker::{PickerMode, PickerModel};
use crate::picker_window::{run_picker, PickerOptions};
use crate::reader::Reader;
use crate::readers::{merge_readings, read_fast, read_slow};
use crate::summary::{summary, ChangeGate};
use crate::tooltip::{TipAction, TipTracker};
use crate::view::{self, Layout, Renderer};
use crate::logfile;

/// How long to wait on exit for in-flight reads to finish (slow / HyperX).
const WAIT_SLOW: Duration = Duration::from_secs(4);
/// Margin so a read waiting at the SystemHid gate (up to 4 s) is not cut short on exit.
const WAIT_FAST: Duration = Duration::from_secs(5);
const WINDOW_CLASS: &str = "DevicesStatusWidgetWnd";
const TITLE: &str = "Devices Status Widget";
/// Process creation flags: the uninstaller must outlive (and not share a console with) this widget.
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
/// The slow timer's period while the device window is open (rows refresh quickly).
const PICKER_SLOW_MS: u32 = 5_000;

struct State {
    /// Drawing window (recreated if Explorer restarts).
    hwnd: HWND,
    cfg: Config,
    cfg_path: PathBuf,
    /// OS UI language, read once at startup (only used when the setting is `Auto`).
    os_lang: Lang,
    slow: Vec<Reading>,
    fast: Option<Reading>,
    visible: Vec<String>,
    /// No list chosen yet (`cfg.visible` is `None`): detected devices are added to `visible`.
    auto_visible: bool,
    autostart: bool,
    light: bool,
    layout: Layout,
    dpi: u32,
    anim_ok: bool,
    animating: bool,
    t0: Instant,
    exe: PathBuf,
    /// Buttons on the taskbar (screen px) the strip keeps clear of; empty = unknown.
    buttons: Vec<Span>,
    /// Size (px) of the last image delivered successfully: the one placement uses.
    img_size: Option<(u32, u32)>,
    /// Last paint error logged (so the log is not flooded).
    last_paint_err: Option<String>,
    embed_failed: bool,
}

pub struct App {
    /// Message-only window: timers and thread notifications (stable).
    msg_hwnd: HWND,
    st: RefCell<State>,
    renderer: Renderer,
    slow_reader: Reader<Vec<Reading>>,
    fast_reader: Reader<Vec<Reading>>,
    /// Where the taskbar's buttons are (UI Automation talks to Explorer: never on this thread).
    buttons_reader: Reader<Option<Vec<Span>>>,
    tip: RefCell<Option<host::Tooltip>>,
    tracker: RefCell<TipTracker>,
    in_menu: Cell<bool>,
    /// The device window is open (its modal loop re-enters this window procedure).
    picker_open: Cell<bool>,
    /// Result of the autostart thread (real state after `set_autostart`).
    autostart_result: Arc<Mutex<Option<bool>>>,
    autostart_busy: Arc<Mutex<bool>>,
    /// The fast timer has moved from its first (offset) firing to the normal period.
    fast_phased: Cell<bool>,
    /// Logitech event readings waiting to be applied (left by the "listener" thread).
    events: Arc<Mutex<Vec<Reading>>>,
    /// Logging of event readings: only when the summary changes.
    event_gate: RefCell<ChangeGate>,
}

impl State {
    /// The language the UI is rendered in: the config setting resolved against the OS language.
    fn lang(&self) -> Lang {
        self.cfg.language.resolve(self.os_lang)
    }
}

impl App {
    fn shown(st: &State) -> Vec<Reading> {
        let all = merge_readings(&st.slow, st.fast.as_ref());
        st.visible
            .iter()
            .map(|id| all.iter().find(|r| &r.id == id).cloned().unwrap_or_else(|| view::off_reading_for_id(id)))
            .collect()
    }

    fn all_readings(st: &State) -> Vec<Reading> {
        merge_readings(&st.slow, st.fast.as_ref())
    }

    /// Recomputes the layout, decides the animation and repaints.
    fn relayout(&self) {
        {
            let mut st = self.st.borrow_mut();
            if st.auto_visible {
                let all = Self::all_readings(&st);
                st.visible = view::adopt_detected(&st.visible, &all);
            }
            let shown = Self::shown(&st);
            st.layout = view::layout(&shown, &st.visible, &self.renderer);
            let animate = st.anim_ok && st.layout.animate;
            if animate != st.animating {
                st.animating = animate;
                if animate {
                    host::set_timer(self.msg_hwnd, host::TIMER_ANIM, host::ANIM_INTERVAL_MS);
                } else {
                    host::kill_timer(self.msg_hwnd, host::TIMER_ANIM);
                }
            }
        }
        self.repaint();
        self.watch();
    }

    /// Draws at the taskbar's scale and delivers the image. Failures are logged only when the
    /// error changes (not at 30 Hz) and recovery is announced.
    fn repaint(&self) {
        let mut st = self.st.borrow_mut();
        let scale = f64::from(st.dpi) / 96.0;
        let secs = st.t0.elapsed().as_secs_f64();
        let period = f64::from(view::STRIPE_PERIOD_S);
        let phase = ((secs % period) / period) as f32;
        let pal = view::palette_for(st.light);
        let outcome = match self.renderer.render(&st.layout, pal, phase, scale as f32) {
            Ok(img) => {
                if window::push_image(st.hwnd, img.width, img.height, &img.bgra_premul) {
                    st.img_size = Some((img.width, img.height));
                    Ok(())
                } else {
                    Err("delivering image failed".to_string())
                }
            }
            Err(e) => Err(format!("paint failed: {e:?}")),
        };
        match outcome {
            Ok(()) => {
                if st.last_paint_err.take().is_some() {
                    logfile::write("paint recovered");
                }
            }
            Err(msg) => {
                if st.last_paint_err.as_deref() != Some(msg.as_str()) {
                    logfile::write(&msg);
                    st.last_paint_err = Some(msg);
                }
            }
        }
    }

    /// Recreates the drawing window and its tooltip (the old one died with `Shell_TrayWnd`).
    fn recreate_window(&self) -> bool {
        match window::create_layered_window(WINDOW_CLASS, Some(host::wndproc)) {
            Ok(h) => {
                logfile::write("window recreated (Explorer restarted)");
                self.st.borrow_mut().hwnd = h;
                *self.tip.borrow_mut() = host::Tooltip::new(h);
                self.tracker.borrow_mut().leave();
                true
            }
            Err(e) => {
                logfile::write(&format!("recreating window failed: {e:?}"));
                false
            }
        }
    }

    /// Every second: theme, re-embed / recreate if Explorer restarted, and place.
    fn watch(&self) {
        let light_now = placement::taskbar_is_light();
        let mut need_paint = false;
        let hwnd = {
            let mut st = self.st.borrow_mut();
            if st.light != light_now {
                st.light = light_now;
                need_paint = true;
            }
            st.hwnd
        };
        if !window::is_window(hwnd) {
            if !self.recreate_window() {
                return;
            }
            need_paint = true; // the new window has no image: paint no matter what
        }
        let hwnd = self.st.borrow().hwnd;
        if window::embed(hwnd).is_none() {
            // No Shell_TrayWnd (Explorer restarting): retried on the next cycle.
            let first = {
                let mut st = self.st.borrow_mut();
                !std::mem::replace(&mut st.embed_failed, true)
            };
            if first {
                logfile::write("embedding failed (retrying every second)");
            }
            if need_paint {
                self.repaint();
            }
            return;
        }
        self.st.borrow_mut().embed_failed = false;
        let dpi = placement::taskbar_dpi();
        {
            let mut st = self.st.borrow_mut();
            if dpi != 0 && dpi != st.dpi {
                st.dpi = dpi;
                need_paint = true;
            }
        }
        if need_paint {
            self.repaint();
        }
        let Some(info) = placement::taskbar_info() else { return };
        let st = self.st.borrow();
        // Size of the image actually delivered (if the last paint failed, that of the previous one).
        let Some((w, h)) = st.img_size else { return };
        let (x, y) = placement::client_origin(&info, (w as i32, h as i32), DEFAULT_MARGIN, &st.buttons);
        window::place(st.hwnd, x, y);
    }

    /// New taskbar button positions: move the strip if they changed.
    fn on_buttons(&self) {
        let Some(found) = self.buttons_reader.take() else { return };
        let buttons = found.unwrap_or_default();
        let changed = {
            let mut st = self.st.borrow_mut();
            let changed = st.buttons != buttons;
            st.buttons = buttons;
            changed
        };
        if changed {
            self.watch();
        }
    }

    fn on_slow(&self) {
        if let Some(r) = self.slow_reader.take() {
            self.st.borrow_mut().slow = r;
            self.relayout();
            self.refresh_tip();
        }
    }

    /// Spontaneous Logitech battery event: replaces the reading with the same id in the slow list.
    fn on_logi_event(&self) {
        let pending = std::mem::take(&mut *self.events.lock().unwrap_or_else(|e| e.into_inner()));
        if pending.is_empty() {
            return;
        }
        let line = {
            let mut st = self.st.borrow_mut();
            let mut changed = Vec::new();
            for r in pending {
                if let Some(slot) = st.slow.iter_mut().find(|s| s.id == r.id) {
                    *slot = r.clone();
                    changed.push(r);
                }
            }
            if changed.is_empty() {
                return;
            }
            self.event_gate.borrow_mut().line(Duration::ZERO, &summary(&changed))
        };
        if let Some(line) = line {
            logfile::write(&format!("listener: {line}"));
        }
        self.relayout();
        self.refresh_tip();
    }

    fn on_fast(&self) {
        if let Some(readings) = self.fast_reader.take() {
            // No reading (the dongle is gone) clears the previous one.
            self.st.borrow_mut().fast = readings.into_iter().next();
            self.relayout();
            self.refresh_tip();
        }
    }

    fn refresh(&self) {
        self.slow_reader.start();
        self.fast_reader.start();
    }

    /// New list of shown devices: saves the config (a failure does not prevent the change in this session).
    fn set_visible(&self, ids: Vec<String>) {
        {
            let mut st = self.st.borrow_mut();
            st.cfg.visible = Some(ids.clone());
            st.auto_visible = false;
            if let Err(e) = save_config(&st.cfg, &st.cfg_path) {
                logfile::write(&format!("saving config failed: {e:?}"));
            }
            st.visible = ids;
        }
        self.relayout();
    }

    /// No list chosen: detected devices are shown again as they appear.
    fn set_visible_auto(&self) {
        {
            let mut st = self.st.borrow_mut();
            st.cfg.visible = None;
            st.auto_visible = true;
            st.visible.clear(); // adopt_detected only adds: start from nothing
            if let Err(e) = save_config(&st.cfg, &st.cfg_path) {
                logfile::write(&format!("saving config failed: {e:?}"));
            }
        }
        self.relayout();
    }

    /// Opens the device window. It is modal with its own message loop, so no `RefCell` borrow
    /// is held across it; a second request while it is open does nothing.
    fn choose_devices(&self) {
        if self.picker_open.replace(true) {
            // Already open: bring it to the front.
            // SAFETY: plain Win32 calls with a static class name.
            unsafe {
                if let Ok(h) = FindWindowW(crate::picker_window::CLASS, None) {
                    let _ = SetForegroundWindow(h);
                }
            }
            return;
        }
        let (lang, preticked) = {
            let st = self.st.borrow();
            let entries = view::menu_entries(&Self::all_readings(&st), &st.visible);
            (st.lang(), view::preticked(&st.visible, &entries))
        };
        // Refresh quickly while the window is open, and start a read now.
        host::set_timer(self.msg_hwnd, host::TIMER_SLOW, PICKER_SLOW_MS);
        self.slow_reader.start();
        let opts = PickerOptions { lang, mode: PickerMode::Choose, autostart: None, warning: None };
        let mut poll = || -> Option<Vec<Reading>> { Some(Self::all_readings(&self.st.borrow())) };
        let outcome = run_picker(None, &opts, PickerModel::new(Some(preticked)), &mut poll);
        host::set_timer(self.msg_hwnd, host::TIMER_SLOW, host::SLOW_INTERVAL_MS);
        self.picker_open.set(false);
        if let Some(o) = outcome {
            match o.visible {
                Some(ids) => self.set_visible(ids),
                None => self.set_visible_auto(),
            }
        }
    }

    /// Starts the uninstaller, which asks for confirmation and stops this widget itself.
    fn uninstall(&self) {
        let (lang, exe) = {
            let st = self.st.borrow();
            (st.lang(), st.exe.clone())
        };
        use std::os::windows::process::CommandExt;
        let spawned = std::process::Command::new(&exe)
            .arg("--uninstall")
            .current_dir(std::env::temp_dir())
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn();
        if let Err(e) = spawned {
            logfile::write(&format!("uninstall: could not start: {e}"));
            let text = format!("{}\n{e}", tr(lang, Text::UninstallError));
            // SAFETY: both strings outlive the call; no owner window (the strip is a taskbar child).
            unsafe {
                MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(TITLE), MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
            }
        }
    }

    /// Saves the chosen language setting and re-renders the texts. A save failure is logged but
    /// does not prevent the change in this session.
    fn set_language(&self, language: Language) {
        {
            let mut st = self.st.borrow_mut();
            if st.cfg.language == language {
                return;
            }
            st.cfg.language = language;
            if let Err(e) = save_config(&st.cfg, &st.cfg_path) {
                logfile::write(&format!("saving config failed: {e:?}"));
            }
        }
        // The menu is rebuilt on every open; the tooltip text depends on the language, so drop
        // the remembered text (it is re-created on the next mouse move).
        self.tracker.borrow_mut().leave();
        if let Some(t) = self.tip.borrow_mut().as_mut() {
            t.hide();
        }
    }

    /// Turns "Start with Windows" on or off on a thread (registry and Startup folder) and notifies when done.
    fn set_autostart(&self, enabled: bool) {
        self.autostart_job(Some(enabled));
    }

    /// Startup migration: the old `BateriaBarra.lnk` shortcut (Python or first Rust version), a legacy
    /// `BateriaBarra` Run value, or a Run value pointing at another program become a Run value for
    /// the current exe, to keep "Start with Windows" and make it start earlier.
    fn migrate_autostart(&self) {
        self.autostart_job(None);
    }

    /// `Some(on)`: enable/disable; `None`: migrate an old shortcut. Always on a thread.
    fn autostart_job(&self, enabled: Option<bool>) {
        {
            let mut busy = self.autostart_busy.lock().unwrap_or_else(|e| e.into_inner());
            if *busy {
                return;
            }
            *busy = true;
        }
        if let Some(on) = enabled {
            self.st.borrow_mut().autostart = on; // optimistic, like the Qt checkbox
        }
        let exe = self.st.borrow().exe.clone();
        let result = Arc::clone(&self.autostart_result);
        let busy = Arc::clone(&self.autostart_busy);
        let notify = host::post_notifier(self.msg_hwnd, host::WM_AUTOSTART_DONE);
        let spawned = std::thread::Builder::new().name("autostart".into()).spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                match enabled {
                    Some(on) => {
                        if let Err(e) = autostart::set_autostart(APP_NAME, on, &exe) {
                            logfile::write(&format!("start with Windows failed: {e:?}"));
                        }
                    }
                    None => match autostart::migrate(APP_NAME, &exe) {
                        Ok(true) => logfile::write(&format!(
                            "start with Windows: moved to the registry (Run) for {}",
                            exe.display()
                        )),
                        Ok(false) => {}
                        Err(e) => logfile::write(&format!("migrating start with Windows failed: {e:?}")),
                    },
                }
                autostart::is_autostart(APP_NAME, &exe)
            }));
            *result.lock().unwrap_or_else(|e| e.into_inner()) = outcome.ok();
            *busy.lock().unwrap_or_else(|e| e.into_inner()) = false;
            notify();
        });
        if spawned.is_err() {
            logfile::write("autostart: could not create the thread");
            *self.autostart_busy.lock().unwrap_or_else(|e| e.into_inner()) = false;
        }
    }

    /// The checkbox reflects the real state (`is_autostart`).
    fn on_autostart_done(&self) {
        let r = self.autostart_result.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(real) = r {
            self.st.borrow_mut().autostart = real;
        }
    }

    fn context_menu(&self, x: i32, y: i32) {
        if self.in_menu.replace(true) {
            return;
        }
        if let Some(t) = self.tip.borrow_mut().as_mut() {
            t.hide();
        }
        self.tracker.borrow_mut().leave();
        let (hwnd, entries, visible, auto, lang, language) = {
            let st = self.st.borrow();
            let readings = Self::all_readings(&st);
            (
                st.hwnd,
                view::menu_entries(&readings, &st.visible),
                st.visible.clone(),
                st.autostart,
                st.lang(),
                st.cfg.language,
            )
        };
        let items = menu::build_menu(lang, &entries, &visible, auto, language);
        let cmd = host::show_menu(hwnd, x, y, &items); // modal: timers keep arriving
        self.in_menu.set(false);
        let Some(choice) = cmd.and_then(|c| menu::decode(c, &entries, &visible, auto)) else { return };
        match choice {
            MenuChoice::Toggle { id, on } => {
                // Readings may have changed while the menu was open: start from the current visible list.
                let current = self.st.borrow().visible.clone();
                self.set_visible(view::toggle_visible(&current, &entries, &id, on));
            }
            MenuChoice::ChooseDevices => self.choose_devices(),
            MenuChoice::Uninstall => self.uninstall(),
            MenuChoice::Refresh => self.refresh(),
            MenuChoice::Autostart(on) => self.set_autostart(on),
            MenuChoice::SetLanguage(language) => self.set_language(language),
            MenuChoice::Quit => host::quit(),
        }
    }

    fn mouse_move(&self, x: i32, y: i32) {
        if self.in_menu.get() {
            return;
        }
        let (hit, cursor) = {
            let st = self.st.borrow();
            let scale = st.dpi as f32 / 96.0;
            let lang = st.lang();
            let hit = view::capsule_at(&st.layout, x as f32 / scale, y as f32 / scale)
                .map(|c| (c.reading.id.clone(), view::tooltip_text(&c.reading, SystemTime::now(), lang)));
            (hit, cursor_pos())
        };
        let action = self.tracker.borrow_mut().update(hit.as_ref().map(|(k, t)| (k.as_str(), t.clone())), cursor);
        self.apply_tip(action);
    }

    /// Refreshes the visible tooltip ("Read N s ago" text, or hides it if the capsule moved).
    fn refresh_tip(&self) {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::ScreenToClient;
        if !self.tracker.borrow().is_shown() || self.in_menu.get() {
            return;
        }
        let (cx, cy) = cursor_pos();
        let hwnd = self.st.borrow().hwnd;
        let mut p = POINT { x: cx, y: cy };
        // SAFETY: pointer to a local struct.
        let ok = unsafe { ScreenToClient(hwnd, &mut p) }.as_bool();
        if ok {
            self.mouse_move(p.x, p.y);
        }
    }

    fn apply_tip(&self, action: TipAction) {
        let mut tip = self.tip.borrow_mut();
        let Some(t) = tip.as_mut() else { return };
        match action {
            TipAction::None => {}
            TipAction::Hide => t.hide(),
            TipAction::SetText(text) => t.set_text(&text),
            TipAction::Show { text, x, y } => t.show(&text, x, y),
        }
    }
}

fn cursor_pos() -> (i32, i32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT::default();
    // SAFETY: pointer to a local struct.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// Adapter for `host`'s `Handler` (calls arrive from the window procedure).
struct Dispatch(Rc<App>);

impl Handler for Dispatch {
    fn on_timer(&self, id: usize) {
        match id {
            host::TIMER_SLOW => {
                self.0.slow_reader.start();
            }
            host::TIMER_FAST => {
                // After the first (offset) firing it moves to the normal period.
                if !self.0.fast_phased.replace(true) {
                    host::set_timer(self.0.msg_hwnd, host::TIMER_FAST, host::FAST_INTERVAL_MS);
                }
                self.0.fast_reader.start();
            }
            host::TIMER_WATCH => {
                self.0.watch();
                self.0.refresh_tip();
            }
            host::TIMER_BUTTONS => {
                self.0.buttons_reader.start();
            }
            host::TIMER_ANIM => {
                let hwnd = self.0.st.borrow().hwnd;
                if window::is_window(hwnd) {
                    self.0.repaint();
                }
            }
            _ => {}
        }
    }
    fn on_message(&self, msg: u32) {
        match msg {
            host::WM_SLOW_DONE => self.0.on_slow(),
            host::WM_FAST_DONE => self.0.on_fast(),
            host::WM_LOGI_EVENT => self.0.on_logi_event(),
            host::WM_AUTOSTART_DONE => self.0.on_autostart_done(),
            host::WM_BUTTONS_DONE => self.0.on_buttons(),
            host::WM_REMOTE_PICKER => self.0.choose_devices(),
            host::WM_REMOTE_QUIT => host::quit(),
            _ => {}
        }
    }
    fn on_mouse_move(&self, x: i32, y: i32) {
        self.0.mouse_move(x, y);
    }
    fn on_mouse_leave(&self) {
        let a = self.0.tracker.borrow_mut().leave();
        self.0.apply_tip(a);
    }
    fn on_context_menu(&self, x: i32, y: i32) {
        self.0.context_menu(x, y);
    }
}

/// "listener" thread: spontaneous battery events from the Logitech receivers (listen-only).
/// Each new reading is left in `events` and the UI is notified.
fn spawn_listener(
    state: Arc<Mutex<LogitechState>>,
    events: Arc<Mutex<Vec<Reading>>>,
    stop: Arc<AtomicBool>,
    notify: impl Fn() + Send + Sync + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let spawned = std::thread::Builder::new().name("listener".into()).spawn(move || {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            listen_events(&SystemHid, &state, &stop, &SystemClock, LISTEN_RETRY, &mut |r| {
                events.lock().unwrap_or_else(|e| e.into_inner()).push(r);
                notify();
            });
        }));
        if outcome.is_err() {
            logfile::write("listener failed");
        }
    });
    match spawned {
        Ok(h) => Some(h),
        Err(e) => {
            logfile::write(&format!("listener: could not create the thread: {e}"));
            None
        }
    }
}

/// Runs the widget until it is closed. Returns the exit code.
///
/// `register`: an installed run that lost its Apps entry (a 0.2.x user who updated by copying the
/// exe) writes the entry and the Start-menu shortcut for this exe; never in portable runs.
pub fn run(register: bool) -> i32 {
    let Some(_guard): Option<SingleInstance> = host::acquire_single_instance(host::MUTEX_NAME) else {
        return 0;
    };
    let _ = logfile::init(&logfile::default_path());
    logfile::write("startup");
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let loc = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        logfile::write(&format!("PANIC in {:?}: {msg} ({loc})", thread.name().unwrap_or("?")));
    }));
    if !host::set_dpi_aware() {
        logfile::write("DPI Per-Monitor-V2 not enabled");
    }

    let renderer = match Renderer::new() {
        Ok(r) => r,
        Err(e) => {
            logfile::write(&format!("Direct2D not available: {e:?}"));
            return 1;
        }
    };
    let (msg_hwnd, hwnd) = match (host::create_message_window(host::MSG_CLASS), window::create_layered_window(WINDOW_CLASS, Some(host::wndproc))) {
        (Ok(m), Ok(h)) => (m, h),
        (m, h) => {
            logfile::write(&format!("creating windows failed: {:?} {:?}", m.err(), h.err()));
            return 1;
        }
    };

    // Config migration from the old BateriaBarra folder, before the config is loaded.
    match migrate_legacy_default() {
        Ok(true) => logfile::write("config: copied from the legacy BateriaBarra folder"),
        Ok(false) => {}
        Err(e) => logfile::write(&format!("config: legacy migration failed: {e:?}")),
    }
    let cfg_path = default_path();
    let cfg = load_config(&cfg_path);
    let auto_visible = cfg.visible.is_none();
    let visible = cfg.visible.clone().unwrap_or_default();
    let exe = std::env::current_exe().unwrap_or_default();
    let in_install_folder = autostart::same_path(&exe.to_string_lossy(), &install::installed_exe().to_string_lossy());
    if register && in_install_folder && !reg::key_exists(install::UNINSTALL_KEY) {
        if let Err(e) = install::write_uninstall_key(&exe, env!("CARGO_PKG_VERSION")) {
            logfile::write(&format!("registering the Apps entry failed: {e}"));
        }
        if let Err(e) = shortcut::create_shortcut(&shortcut::start_menu_shortcut(), &exe) {
            logfile::write(&format!("creating the Start-menu shortcut failed: {e}"));
        }
    }

    let logi = Arc::new(Mutex::new(LogitechState::default()));
    let logi_slow = Arc::clone(&logi);
    let mut hyperx = HyperxState::default();
    let slow_reader = Reader::new("slow", move || read_slow(&logi_slow), |r| summary(r), host::post_notifier(msg_hwnd, host::WM_SLOW_DONE));
    let fast_reader = Reader::new("hyperx", move || read_fast(&mut hyperx), |r| summary(r), host::post_notifier(msg_hwnd, host::WM_FAST_DONE));

    let buttons_reader = Reader::new(
        "taskbar",
        placement::taskbar_buttons,
        |r: &Option<Vec<Span>>| if r.is_some() { "buttons read".into() } else { "buttons unavailable".into() },
        host::post_notifier(msg_hwnd, host::WM_BUTTONS_DONE),
    );

    let events: Arc<Mutex<Vec<Reading>>> = Arc::new(Mutex::new(Vec::new()));
    let stop_listen = Arc::new(AtomicBool::new(false));
    let listener = spawn_listener(logi, Arc::clone(&events), Arc::clone(&stop_listen), host::post_notifier(msg_hwnd, host::WM_LOGI_EVENT));

    let empty = view::layout(&[], &visible, &renderer);
    let app = Rc::new(App {
        msg_hwnd,
        st: RefCell::new(State {
            hwnd,
            cfg,
            cfg_path,
            os_lang: os_lang(),
            slow: vec![],
            fast: None,
            visible,
            auto_visible,
            // Registry read, cheap on the UI thread; `migrate_autostart` corrects it later.
            autostart: autostart::is_autostart(APP_NAME, &exe),
            light: false,
            layout: empty,
            dpi: placement::taskbar_dpi().max(96),
            anim_ok: view::animations_enabled(),
            animating: false,
            t0: Instant::now(),
            exe,
            buttons: Vec::new(),
            img_size: None,
            last_paint_err: None,
            embed_failed: false,
        }),
        renderer,
        slow_reader,
        fast_reader,
        buttons_reader,
        tip: RefCell::new(host::Tooltip::new(hwnd)),
        tracker: RefCell::new(TipTracker::default()),
        in_menu: Cell::new(false),
        picker_open: Cell::new(false),
        autostart_result: Arc::new(Mutex::new(None)),
        autostart_busy: Arc::new(Mutex::new(false)),
        fast_phased: Cell::new(false),
        events: Arc::clone(&events),
        event_gate: RefCell::new(ChangeGate::default()),
    });
    host::set_handler(Rc::new(Dispatch(Rc::clone(&app))));

    app.relayout(); // paints the initial state and places the window
    app.refresh();
    app.buttons_reader.start();
    if register {
        app.migrate_autostart();
    }
    host::set_timer(msg_hwnd, host::TIMER_SLOW, host::SLOW_INTERVAL_MS);
    host::set_timer(msg_hwnd, host::TIMER_FAST, host::FAST_PHASE_MS);
    host::set_timer(msg_hwnd, host::TIMER_WATCH, host::WATCH_INTERVAL_MS);
    host::set_timer(msg_hwnd, host::TIMER_BUTTONS, host::BUTTONS_INTERVAL_MS);

    let code = host::run_message_loop();

    // Windows are destroyed first (the drawing window is a child of the taskbar: if we waited
    // without pumping messages, Explorer would hang); then we wait for the reads.
    let hwnd = app.st.borrow().hwnd;
    *app.tip.borrow_mut() = None;
    host::destroy_window(hwnd);
    host::destroy_window(msg_hwnd);
    app.slow_reader.wait_idle(WAIT_SLOW);
    app.fast_reader.wait_idle(WAIT_FAST);
    app.buttons_reader.wait_idle(WAIT_SLOW);
    stop_listen.store(true, Ordering::SeqCst);
    if let Some(h) = listener {
        let _ = h.join(); // checks the signal at least every second
    }
    // Autostart thread in progress: short wait so it is not left half done.
    let t0 = Instant::now();
    while *app.autostart_busy.lock().unwrap_or_else(|e| e.into_inner()) && t0.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(50));
    }
    code
}
