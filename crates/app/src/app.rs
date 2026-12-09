//! La aplicación: equivale a `App` + `main()` de `bateria_barra/main.py` y a la parte de interacción
//! de `widget.py`. Todo lo de la vista pasa por `crate::view` (provisional hasta que llegue dsw-view).
use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use dsw_core::Reading;
use dsw_hyperx::{query_hyperx, HyperxState, SystemHid};
use dsw_logitech::{listen_events, query_logitech, LogitechState, SystemClock, LISTEN_RETRY};
use dsw_shell::placement::{self, DEFAULT_MARGIN};
use dsw_shell::window;
use dsw_system::autostart::{self, APP_NAME};
use dsw_system::bluetooth::{dedupe, read_bt_devices};
use dsw_system::config::{default_path, load_config, save_config, Config};
use windows::Win32::Foundation::HWND;

use crate::host::{self, Handler, SingleInstance};
use crate::menu::{self, MenuChoice};
use crate::reader::Reader;
use crate::summary::{summary, ChangeGate};
use crate::tooltip::{TipAction, TipTracker};
use crate::view::{self, Layout, Renderer};
use crate::logfile;

/// Tiempo de espera al salir a que terminen las lecturas en curso (lento / HyperX).
const WAIT_SLOW: Duration = Duration::from_secs(4);
/// Margen para que una lectura que espera en la puerta de SystemHid (hasta 4 s) no se corte al salir.
const WAIT_FAST: Duration = Duration::from_secs(5);
/// Igual que `query_hyperx()` de Python.
const HYPERX_TIMEOUT_MS: i32 = 1500;
const WINDOW_CLASS: &str = "BateriaBarraWnd";
const MSG_CLASS: &str = "BateriaBarraMsg";

/// `dedupe(lento + rápido)`.
pub fn merge_readings(slow: &[Reading], fast: Option<&Reading>) -> Vec<Reading> {
    let mut v: Vec<Reading> = slow.to_vec();
    v.extend(fast.cloned());
    dedupe(v)
}

fn read_slow(state: &Mutex<LogitechState>) -> Vec<Reading> {
    let mut out = Vec::new();
    match catch_unwind(AssertUnwindSafe(read_bt_devices)) {
        Ok(v) => out.extend(v),
        Err(_) => logfile::write("lector falló: bluetooth"),
    }
    // El cerrojo se mantiene durante la consulta (hasta ~4 s): la escucha de eventos espera.
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    match catch_unwind(AssertUnwindSafe(|| query_logitech(&SystemHid, &mut guard))) {
        Ok(v) => out.extend(v),
        Err(_) => logfile::write("lector falló: logitech"),
    }
    out
}

fn read_fast(state: &mut HyperxState) -> Vec<Reading> {
    match catch_unwind(AssertUnwindSafe(|| query_hyperx(&SystemHid, state, HYPERX_TIMEOUT_MS))) {
        Ok(r) => vec![r],
        Err(_) => {
            logfile::write("lector HyperX falló");
            vec![]
        }
    }
}

struct State {
    /// Ventana de dibujo (se recrea si el Explorador se reinicia).
    hwnd: HWND,
    cfg: Config,
    cfg_path: PathBuf,
    slow: Vec<Reading>,
    fast: Option<Reading>,
    visible: Vec<String>,
    autostart: bool,
    light: bool,
    layout: Layout,
    dpi: u32,
    anim_ok: bool,
    animating: bool,
    t0: Instant,
    exe: PathBuf,
    /// Tamaño (px) de la última imagen entregada con éxito: el que usa la colocación.
    img_size: Option<(u32, u32)>,
    /// Último error de dibujo registrado (para no inundar el registro).
    last_paint_err: Option<String>,
    embed_failed: bool,
}

pub struct App {
    /// Ventana solo de mensajes: temporizadores y avisos de hilos (estable).
    msg_hwnd: HWND,
    st: RefCell<State>,
    renderer: Renderer,
    slow_reader: Reader<Vec<Reading>>,
    fast_reader: Reader<Vec<Reading>>,
    tip: RefCell<Option<host::Tooltip>>,
    tracker: RefCell<TipTracker>,
    in_menu: Cell<bool>,
    /// Resultado del hilo de autoarranque (estado real tras `set_autostart`).
    autostart_result: Arc<Mutex<Option<bool>>>,
    autostart_busy: Arc<Mutex<bool>>,
    /// El temporizador rápido ya pasó de su primer disparo (desfasado) al periodo normal.
    fast_phased: Cell<bool>,
    /// Lecturas de eventos Logitech pendientes de aplicar (las deja el hilo "escucha-logitech").
    events: Arc<Mutex<Vec<Reading>>>,
    /// Registro de las lecturas por evento: solo cuando cambia el resumen.
    event_gate: RefCell<ChangeGate>,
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

    /// `_relayout` de Python: recalcula, decide la animación y repinta.
    fn relayout(&self) {
        {
            let mut st = self.st.borrow_mut();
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

    /// Dibuja a la escala de la barra y entrega la imagen. Los fallos se registran solo al
    /// cambiar el error (no a 30 Hz) y se avisa de la recuperación.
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
                    Err("entregar imagen falló".to_string())
                }
            }
            Err(e) => Err(format!("dibujo falló: {e:?}")),
        };
        match outcome {
            Ok(()) => {
                if st.last_paint_err.take().is_some() {
                    logfile::write("dibujo recuperado");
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

    /// Recrea la ventana de dibujo y su tooltip (la antigua murió con `Shell_TrayWnd`).
    fn recreate_window(&self) -> bool {
        match window::create_layered_window(WINDOW_CLASS, Some(host::wndproc)) {
            Ok(h) => {
                logfile::write("ventana recreada (Explorador reiniciado)");
                self.st.borrow_mut().hwnd = h;
                *self.tip.borrow_mut() = host::Tooltip::new(h);
                self.tracker.borrow_mut().leave();
                true
            }
            Err(e) => {
                logfile::write(&format!("recrear ventana falló: {e:?}"));
                false
            }
        }
    }

    /// `_watch`: tema, reincrustar / recrear si el Explorador se reinició, y colocar.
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
            need_paint = true; // la ventana nueva no tiene imagen: se pinta pase lo que pase
        }
        let hwnd = self.st.borrow().hwnd;
        if window::embed(hwnd).is_none() {
            // Sin Shell_TrayWnd (Explorador reiniciándose): se reintenta en el siguiente ciclo.
            let first = {
                let mut st = self.st.borrow_mut();
                !std::mem::replace(&mut st.embed_failed, true)
            };
            if first {
                logfile::write("incrustar falló (se reintenta cada segundo)");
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
        // Tamaño de la imagen realmente entregada (si el último dibujo falló, el de la anterior).
        let Some((w, h)) = st.img_size else { return };
        let (x, y) = placement::client_origin(&info, (w as i32, h as i32), DEFAULT_MARGIN);
        window::place(st.hwnd, x, y);
    }

    fn on_slow(&self) {
        if let Some(r) = self.slow_reader.take() {
            self.st.borrow_mut().slow = r;
            self.relayout();
            self.refresh_tip();
        }
    }

    /// Evento espontáneo de batería Logitech: sustituye la lectura del mismo id en la lista lenta.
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
            logfile::write(&format!("escucha: {line}"));
        }
        self.relayout();
        self.refresh_tip();
    }

    fn on_fast(&self) {
        if let Some(first) = self.fast_reader.take().and_then(|r| r.into_iter().next()) {
            self.st.borrow_mut().fast = Some(first);
            self.relayout();
            self.refresh_tip();
        }
    }

    fn refresh(&self) {
        self.slow_reader.start();
        self.fast_reader.start();
    }

    /// `_on_visibility`: guarda la configuración (un fallo no impide el cambio en esta sesión).
    fn set_visible(&self, ids: Vec<String>) {
        {
            let mut st = self.st.borrow_mut();
            st.cfg.visible = ids.clone();
            if let Err(e) = save_config(&st.cfg, &st.cfg_path) {
                logfile::write(&format!("guardar config falló: {e:?}"));
            }
            st.visible = ids;
        }
        self.relayout();
    }

    /// `_on_autostart`: `set_autostart` lanza PowerShell (~1 s): va en un hilo y avisa al terminar.
    fn set_autostart(&self, enabled: bool) {
        self.autostart_job(Some(enabled));
    }

    /// Migración al arrancar: el acceso directo antiguo `BateriaBarra.lnk` (Python o 1.ª versión
    /// Rust) o un valor Run hacia otro programa pasan a un valor Run hacia el exe actual, para
    /// conservar "Arrancar con Windows" y que arranque antes.
    fn migrate_autostart(&self) {
        self.autostart_job(None);
    }

    /// `Some(on)`: activar/desactivar; `None`: migrar un acceso directo antiguo. Siempre en un hilo.
    fn autostart_job(&self, enabled: Option<bool>) {
        {
            let mut busy = self.autostart_busy.lock().unwrap_or_else(|e| e.into_inner());
            if *busy {
                return;
            }
            *busy = true;
        }
        if let Some(on) = enabled {
            self.st.borrow_mut().autostart = on; // optimista, como la casilla de Qt
        }
        let exe = self.st.borrow().exe.clone();
        let result = Arc::clone(&self.autostart_result);
        let busy = Arc::clone(&self.autostart_busy);
        let notify = host::post_notifier(self.msg_hwnd, host::WM_AUTOSTART_DONE);
        let spawned = std::thread::Builder::new().name("autoarranque".into()).spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                match enabled {
                    Some(on) => {
                        if let Err(e) = autostart::set_autostart(APP_NAME, on, &exe) {
                            logfile::write(&format!("arranque con Windows falló: {e:?}"));
                        }
                    }
                    None => match autostart::migrate(APP_NAME, &exe) {
                        Ok(true) => logfile::write(&format!(
                            "arranque con Windows: pasado al registro (Run) hacia {}",
                            exe.display()
                        )),
                        Ok(false) => {}
                        Err(e) => logfile::write(&format!("migrar el arranque con Windows falló: {e:?}")),
                    },
                }
                autostart::is_autostart(APP_NAME, &exe)
            }));
            *result.lock().unwrap_or_else(|e| e.into_inner()) = outcome.ok();
            *busy.lock().unwrap_or_else(|e| e.into_inner()) = false;
            notify();
        });
        if spawned.is_err() {
            logfile::write("autoarranque: no se pudo crear el hilo");
            *self.autostart_busy.lock().unwrap_or_else(|e| e.into_inner()) = false;
        }
    }

    /// La casilla refleja el estado real (`is_autostart`).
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
        let (hwnd, entries, visible, auto) = {
            let st = self.st.borrow();
            let readings = Self::all_readings(&st);
            (st.hwnd, view::menu_entries(&readings, &st.visible), st.visible.clone(), st.autostart)
        };
        let items = menu::build_menu(&entries, &visible, auto);
        let cmd = host::show_menu(hwnd, x, y, &items); // modal: los temporizadores siguen entrando
        self.in_menu.set(false);
        let Some(choice) = cmd.and_then(|c| menu::decode(c, &entries, &visible, auto)) else { return };
        match choice {
            MenuChoice::Toggle { id, on } => {
                // Las lecturas pudieron cambiar con el menú abierto: se parte de la lista visible actual.
                let current = self.st.borrow().visible.clone();
                self.set_visible(view::toggle_visible(&current, &entries, &id, on));
            }
            MenuChoice::Refresh => self.refresh(),
            MenuChoice::Autostart(on) => self.set_autostart(on),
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
            let hit = view::capsule_at(&st.layout, x as f32 / scale, y as f32 / scale)
                .map(|c| (c.reading.id.clone(), view::tooltip_text(&c.reading, SystemTime::now())));
            (hit, cursor_pos())
        };
        let action = self.tracker.borrow_mut().update(hit.as_ref().map(|(k, t)| (k.as_str(), t.clone())), cursor);
        self.apply_tip(action);
    }

    /// Refresca el tooltip visible (texto "Leído hace N s", u ocultarlo si la cápsula se movió).
    fn refresh_tip(&self) {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::ScreenToClient;
        if !self.tracker.borrow().is_shown() || self.in_menu.get() {
            return;
        }
        let (cx, cy) = cursor_pos();
        let hwnd = self.st.borrow().hwnd;
        let mut p = POINT { x: cx, y: cy };
        // SAFETY: puntero a una estructura local.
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
    // SAFETY: puntero a una estructura local.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// Adaptador del `Handler` de `host` (las llamadas llegan del procedimiento de ventana).
struct Dispatch(Rc<App>);

impl Handler for Dispatch {
    fn on_timer(&self, id: usize) {
        match id {
            host::TIMER_SLOW => {
                self.0.slow_reader.start();
            }
            host::TIMER_FAST => {
                // Tras el primer disparo (desfasado) pasa al periodo normal.
                if !self.0.fast_phased.replace(true) {
                    host::set_timer(self.0.msg_hwnd, host::TIMER_FAST, host::FAST_INTERVAL_MS);
                }
                self.0.fast_reader.start();
            }
            host::TIMER_WATCH => {
                self.0.watch();
                self.0.refresh_tip();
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

/// Hilo "escucha-logitech": eventos de batería espontáneos de los receptores Logitech (solo
/// escucha). Cada lectura nueva se deja en `events` y se avisa a la interfaz.
fn spawn_listener(
    state: Arc<Mutex<LogitechState>>,
    events: Arc<Mutex<Vec<Reading>>>,
    stop: Arc<AtomicBool>,
    notify: impl Fn() + Send + Sync + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let spawned = std::thread::Builder::new().name("escucha-logitech".into()).spawn(move || {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            listen_events(&SystemHid, &state, &stop, &SystemClock, LISTEN_RETRY, &mut |r| {
                events.lock().unwrap_or_else(|e| e.into_inner()).push(r);
                notify();
            });
        }));
        if outcome.is_err() {
            logfile::write("escucha-logitech falló");
        }
    });
    match spawned {
        Ok(h) => Some(h),
        Err(e) => {
            logfile::write(&format!("escucha-logitech: no se pudo crear el hilo: {e}"));
            None
        }
    }
}

/// `main()` de Python. Devuelve el código de salida.
pub fn run() -> i32 {
    let Some(_guard): Option<SingleInstance> = host::acquire_single_instance(host::MUTEX_NAME) else {
        return 0;
    };
    let _ = logfile::init(&logfile::default_path());
    logfile::write("arranque");
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(sin mensaje)".into());
        let loc = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        logfile::write(&format!("PÁNICO en {:?}: {msg} ({loc})", thread.name().unwrap_or("?")));
    }));
    if !host::set_dpi_aware() {
        logfile::write("DPI Per-Monitor-V2 no activado");
    }

    let renderer = match Renderer::new() {
        Ok(r) => r,
        Err(e) => {
            logfile::write(&format!("Direct2D no disponible: {e:?}"));
            return 1;
        }
    };
    let (msg_hwnd, hwnd) = match (host::create_message_window(MSG_CLASS), window::create_layered_window(WINDOW_CLASS, Some(host::wndproc))) {
        (Ok(m), Ok(h)) => (m, h),
        (m, h) => {
            logfile::write(&format!("crear ventanas falló: {:?} {:?}", m.err(), h.err()));
            return 1;
        }
    };

    let cfg_path = default_path();
    let cfg = load_config(&cfg_path);
    let visible = cfg.visible.clone();
    let exe = std::env::current_exe().unwrap_or_default();

    let logi = Arc::new(Mutex::new(LogitechState::default()));
    let logi_slow = Arc::clone(&logi);
    let mut hyperx = HyperxState::default();
    let slow_reader = Reader::new("lento", move || read_slow(&logi_slow), |r| summary(r), host::post_notifier(msg_hwnd, host::WM_SLOW_DONE));
    let fast_reader = Reader::new("hyperx", move || read_fast(&mut hyperx), |r| summary(r), host::post_notifier(msg_hwnd, host::WM_FAST_DONE));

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
            slow: vec![],
            fast: None,
            visible,
            // Lectura de registro, barata en el hilo de la UI; `migrate_autostart` lo corrige luego.
            autostart: autostart::is_autostart(APP_NAME, &exe),
            light: false,
            layout: empty,
            dpi: placement::taskbar_dpi().max(96),
            anim_ok: view::animations_enabled(),
            animating: false,
            t0: Instant::now(),
            exe,
            img_size: None,
            last_paint_err: None,
            embed_failed: false,
        }),
        renderer,
        slow_reader,
        fast_reader,
        tip: RefCell::new(host::Tooltip::new(hwnd)),
        tracker: RefCell::new(TipTracker::default()),
        in_menu: Cell::new(false),
        autostart_result: Arc::new(Mutex::new(None)),
        autostart_busy: Arc::new(Mutex::new(false)),
        fast_phased: Cell::new(false),
        events: Arc::clone(&events),
        event_gate: RefCell::new(ChangeGate::default()),
    });
    host::set_handler(Rc::new(Dispatch(Rc::clone(&app))));

    app.relayout(); // pinta el estado inicial y coloca la ventana
    app.refresh();
    app.migrate_autostart();
    host::set_timer(msg_hwnd, host::TIMER_SLOW, host::SLOW_INTERVAL_MS);
    host::set_timer(msg_hwnd, host::TIMER_FAST, host::FAST_PHASE_MS);
    host::set_timer(msg_hwnd, host::TIMER_WATCH, host::WATCH_INTERVAL_MS);

    let code = host::run_message_loop();

    // Primero se destruyen las ventanas (la de dibujo es hija de la barra: si esperásemos sin
    // bombear mensajes, el Explorador se quedaría bloqueado); después se espera a las lecturas.
    let hwnd = app.st.borrow().hwnd;
    *app.tip.borrow_mut() = None;
    host::destroy_window(hwnd);
    host::destroy_window(msg_hwnd);
    app.slow_reader.wait_idle(WAIT_SLOW);
    app.fast_reader.wait_idle(WAIT_FAST);
    stop_listen.store(true, Ordering::SeqCst);
    if let Some(h) = listener {
        let _ = h.join(); // comprueba la señal al menos cada segundo
    }
    // Hilo de autoarranque en curso (PowerShell): espera corta para no dejarlo a medias.
    let t0 = Instant::now();
    while *app.autostart_busy.lock().unwrap_or_else(|e| e.into_inner()) && t0.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(50));
    }
    code
}
