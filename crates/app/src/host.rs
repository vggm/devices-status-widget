//! Win32 puro: instancia única, DPI, aviso desde hilos, procedimiento de ventana, temporizadores,
//! bucle de mensajes, menú emergente y tooltip.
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
    TOOLTIPS_CLASSW, TTF_ABSOLUTE, TTF_TRACK, TTM_ADDTOOLW, TTM_GETBUBBLESIZE, TTM_SETMAXTIPWIDTH,
    TTM_TRACKACTIVATE, TTM_TRACKPOSITION, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW,
    GetMessageW, KillTimer, PostMessageW, PostQuitMessage, SendMessageW, SetForegroundWindow, SetTimer,
    ShowWindow, TrackPopupMenu, TranslateMessage, MA_NOACTIVATE, MF_CHECKED, MF_DISABLED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MSG, SW_HIDE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NULL, WM_RBUTTONUP,
    WM_TIMER, WS_EX_TOPMOST, WS_POPUP,
};

use crate::menu::{escape_label, MenuItem};

// ---- mensajes y temporizadores ---------------------------------------------------------------

/// Aviso de que el lector lento (Bluetooth + Logitech) ha dejado resultado.
pub const WM_SLOW_DONE: u32 = WM_APP + 1;
/// Aviso de que el lector rápido (HyperX) ha dejado resultado.
pub const WM_FAST_DONE: u32 = WM_APP + 2;

/// No exportado por `windows`.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// El hilo de "Arrancar con Windows" ha terminado.
pub const WM_AUTOSTART_DONE: u32 = WM_APP + 3;
/// La escucha de eventos Logitech ha dejado una lectura nueva.
pub const WM_LOGI_EVENT: u32 = WM_APP + 4;

pub const TIMER_SLOW: usize = 1;
pub const TIMER_FAST: usize = 2;
pub const TIMER_WATCH: usize = 3;
pub const TIMER_ANIM: usize = 4;

pub const SLOW_INTERVAL_MS: u32 = 60_000;
/// Los HyperX avisan al instante de apagado/carga y preguntarles cuesta ~0,1 s: se leen a menudo.
pub const FAST_INTERVAL_MS: u32 = 5_000;
/// Primer disparo del temporizador rápido: desfasado medio periodo para que sus ticks (2,5 s + k·5 s)
/// nunca coincidan con los del lento (múltiplos de 60 s) y no se disputen la puerta de SystemHid.
pub const FAST_PHASE_MS: u32 = 2_500;
/// Recolocar y volver a incrustar si el Explorador se reinicia.
pub const WATCH_INTERVAL_MS: u32 = 1_000;
pub const ANIM_INTERVAL_MS: u32 = 33;

// ---- instancia única ---------------------------------------------------------------------------

pub const MUTEX_NAME: &str = "BateriaBarra_SingleInstance";

/// Mutex con nombre; se libera al soltarlo.
pub struct SingleInstance(HANDLE);

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: el manejador lo creó CreateMutexW y solo se cierra aquí.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// `Some(guard)` si somos la primera instancia con ese nombre; `None` si ya hay otra (o falla).
pub fn acquire_single_instance(name: &str) -> Option<SingleInstance> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` termina en nulo y vive durante la llamada.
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

/// Per-Monitor-V2 (debe llamarse antes de crear ventanas).
pub fn set_dpi_aware() -> bool {
    // SAFETY: sin punteros.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() }
}

// ---- aviso desde otros hilos -----------------------------------------------------------------

/// Closure `Send + Sync` que hace `PostMessage(hwnd, msg)` (el HWND se guarda como entero).
pub fn post_notifier(hwnd: HWND, msg: u32) -> impl Fn() + Send + Sync + 'static {
    let raw = hwnd.0 as isize;
    move || {
        // SAFETY: si la ventana ya no existe, PostMessage falla sin más.
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

// ---- procedimiento de ventana ------------------------------------------------------------------

/// Lo que la aplicación implementa; se llama siempre en el hilo de la ventana.
/// Los métodos toman `&self` (la implementación usa `RefCell`) porque un menú modal vuelve a
/// entrar en el procedimiento de ventana mientras `on_context_menu` sigue en la pila.
pub trait Handler {
    fn on_timer(&self, _id: usize) {}
    /// `WM_SLOW_DONE` / `WM_FAST_DONE`.
    fn on_message(&self, _msg: u32) {}
    /// Coordenadas de cliente en píxeles físicos.
    fn on_mouse_move(&self, _x: i32, _y: i32) {}
    fn on_mouse_leave(&self) {}
    /// Coordenadas de pantalla.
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

/// Pasar a `dsw_shell::window::create_layered_window(class, Some(host::wndproc))`.
///
/// # Safety
/// Es un procedimiento de ventana: solo lo invoca Windows con argumentos válidos.
pub unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            if let Some(h) = handler() {
                h.on_timer(wparam.0);
            }
            LRESULT(0)
        }
        WM_SLOW_DONE | WM_FAST_DONE | WM_AUTOSTART_DONE | WM_LOGI_EVENT => {
            if let Some(h) = handler() {
                h.on_message(msg);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // Pide WM_MOUSELEAVE para ocultar el tooltip al salir.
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
        // Un clic no debe activar la ventana ni robar el foco a la barra.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // WM_DESTROY no sale de la app: la ventana de dibujo muere con el Explorador y se recrea.
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Ventana solo de mensajes (nunca se recrea): recibe temporizadores y avisos de los hilos, aunque
/// la ventana de dibujo muera con el Explorador.
pub fn create_message_window(class_name: &str) -> windows::core::Result<HWND> {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{RegisterClassW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW};
    let name = wide(class_name);
    // SAFETY: `name` vive durante las llamadas.
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc); // si ya existe, se reutiliza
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

// ---- temporizadores y bucle --------------------------------------------------------------------

pub fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: temporizador de ventana sin función de retorno (llega como WM_TIMER).
    unsafe {
        SetTimer(Some(hwnd), id, ms, None);
    }
}

pub fn kill_timer(hwnd: HWND, id: usize) {
    // SAFETY: ver set_timer.
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
}

/// Bucle de mensajes hasta `PostQuitMessage`. Devuelve el código de salida.
pub fn run_message_loop() -> i32 {
    let mut msg = MSG::default();
    // SAFETY: bucle estándar; GetMessageW devuelve 0 en WM_QUIT y -1 en error.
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
    // SAFETY: sin punteros.
    unsafe { PostQuitMessage(0) }
}

pub fn destroy_window(hwnd: HWND) {
    // SAFETY: solo desde el hilo que la creó.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

// ---- menú emergente ----------------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Muestra el menú en `(x, y)` de pantalla y devuelve el comando elegido (`None` si se cerró).
pub fn show_menu(hwnd: HWND, x: i32, y: i32, items: &[MenuItem]) -> Option<u32> {
    // SAFETY: los textos viven hasta después de AppendMenuW (que los copia); el menú se destruye al final.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for it in items {
            match it {
                MenuItem::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
                MenuItem::Item { cmd, label, checked, enabled } => {
                    let mut flags = MF_STRING;
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    if !*enabled {
                        flags |= MF_DISABLED | MF_GRAYED;
                    }
                    let text = wide(&escape_label(label));
                    let _ = AppendMenuW(menu, flags, *cmd as usize, PCWSTR(text.as_ptr()));
                }
            }
        }
        // Necesario para que el menú se cierre al hacer clic fuera.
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

/// Control de tooltip "de seguimiento": lo colocamos y mostramos a mano, con texto de varias líneas.
pub struct Tooltip {
    hwnd: HWND,
    owner: HWND,
    active: bool,
}

const TIP_ID: usize = 1;

impl Tooltip {
    pub fn new(owner: HWND) -> Option<Tooltip> {
        // SAFETY: crea un control estándar; la TOOLINFO solo se lee durante la llamada.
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
            let mut tip = Tooltip { hwnd, owner, active: false };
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

    /// Muestra `text` (líneas separadas por `\n`) cerca de `(x, y)` de pantalla.
    pub fn show(&mut self, text: &str, x: i32, y: i32) {
        let mut buf = wide(text);
        // SAFETY: `buf` vive durante las llamadas; el control copia el texto.
        unsafe {
            let mut ti = self.info(PWSTR(buf.as_mut_ptr()));
            SendMessageW(self.hwnd, TTM_UPDATETIPTEXTW, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
            // Tamaño real (tras actualizar el texto) para colocarlo dentro del monitor.
            let sz = SendMessageW(self.hwnd, TTM_GETBUBBLESIZE, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize))).0;
            let (w, h) = (loword_i(sz), hiword_i(sz));
            let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let (px, py) = if GetMonitorInfoW(mon, &mut mi).as_bool() {
                let r = mi.rcMonitor;
                crate::tooltip::tip_position((x, y), (w, h), (r.left, r.top, r.right, r.bottom))
            } else {
                (x, y)
            };
            let pos = ((py as u16 as u32) << 16 | (px as u16 as u32)) as isize;
            SendMessageW(self.hwnd, TTM_TRACKPOSITION, Some(WPARAM(0)), Some(LPARAM(pos)));
            SendMessageW(self.hwnd, TTM_TRACKACTIVATE, Some(WPARAM(1)), Some(LPARAM(&mut ti as *mut _ as isize)));
        }
        self.active = true;
    }

    /// Cambia el texto del tooltip visible sin moverlo.
    pub fn set_text(&mut self, text: &str) {
        if !self.active {
            return;
        }
        let mut buf = wide(text);
        // SAFETY: `buf` vive durante la llamada; el control copia el texto.
        unsafe {
            let mut ti = self.info(PWSTR(buf.as_mut_ptr()));
            SendMessageW(self.hwnd, TTM_UPDATETIPTEXTW, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
        }
    }

    pub fn hide(&mut self) {
        if !self.active {
            return;
        }
        // SAFETY: ver show.
        unsafe {
            let mut ti = self.info(PWSTR::null());
            SendMessageW(self.hwnd, TTM_TRACKACTIVATE, Some(WPARAM(0)), Some(LPARAM(&mut ti as *mut _ as isize)));
        }
        self.active = false;
    }
}

impl Drop for Tooltip {
    fn drop(&mut self) {
        // SAFETY: el control lo creamos nosotros.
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
        // Ticks rápidos: FAST_PHASE + k*FAST_INTERVAL; lentos: j*SLOW_INTERVAL (j >= 1).
        let slow_period = SLOW_INTERVAL_MS as u64;
        let mut t = FAST_PHASE_MS as u64;
        while t < 10 * slow_period {
            assert_ne!(t % slow_period, 0, "coinciden en {t} ms");
            t += FAST_INTERVAL_MS as u64;
        }
        // Y quedan lejos (>= 2 s) de cada tick lento.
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
        create_message_window("BateriaBarraTestHost").expect("ventana de mensajes")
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
    fn mutex_unico_por_nombre() {
        let name = "BateriaBarra_SingleInstance_Test";
        let first = acquire_single_instance(name);
        assert!(first.is_some());
        assert!(acquire_single_instance(name).is_none());
        drop(first);
        assert!(acquire_single_instance(name).is_some());
    }

    #[test]
    fn dpi_per_monitor_v2() {
        // Puede fallar si el proceso ya tenía contexto (manifiesto): ambos casos son válidos,
        // solo se comprueba que no entra en pánico.
        let _ = set_dpi_aware();
    }

    #[test]
    fn timers_y_avisos_de_lector_llegan_al_hilo_de_la_ventana() {
        let probe = Rc::new(Probe::default());
        set_handler(probe.clone());
        let hwnd = message_window();
        set_timer(hwnd, TIMER_ANIM, ANIM_INTERVAL_MS);
        let slow = Reader::new("lento", || 5u32, |v| v.to_string(), post_notifier(hwnd, WM_SLOW_DONE));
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

    #[test]
    fn tooltip_se_crea_muestra_y_oculta() {
        let hwnd = message_window();
        let mut tip = Tooltip::new(hwnd).expect("tooltip");
        tip.show("Ratón\n80 % · sin cargar\nLeído hace 3 s", 500, 500);
        tip.hide();
        drop(tip);
        destroy_window(hwnd);
    }
}
