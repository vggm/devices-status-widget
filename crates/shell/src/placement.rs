//! Colocación de la tira sobre la barra de tareas.
//!
//! Todas las coordenadas están en PÍXELES FÍSICOS de pantalla.

/// Rectángulo en píxeles (como `RECT` de Windows).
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
    /// Rect de la barra (px físicos).
    pub rect: Rect,
    pub aligned_left: bool,
    /// x izquierda de la zona de bandeja (px físicos).
    pub tray_left: Option<i32>,
    pub autohide: bool,
    /// Rect del monitor de la barra (solo se rellena con auto-ocultar).
    pub monitor: Option<Rect>,
}

impl TaskbarInfo {
    /// Barra sin auto-ocultar ni monitor (valores por defecto de Python).
    pub const fn new(rect: Rect, aligned_left: bool, tray_left: Option<i32>) -> Self {
        TaskbarInfo { rect, aligned_left, tray_left, autohide: false, monitor: None }
    }
}

/// Margen por defecto entre la tira y el borde/bandeja.
pub const DEFAULT_MARGIN: i32 = 12;

/// Esquina superior izquierda (px físicos) del widget de tamaño `size` (ancho, alto).
pub fn compute_origin(info: &TaskbarInfo, size: (i32, i32), margin: i32) -> (i32, i32) {
    let Rect { left, top, right, bottom } = info.rect;
    let (width, height) = size;
    let x = if !info.aligned_left {
        left + margin
    } else if let Some(tray) = info.tray_left {
        tray - margin - width
    } else {
        right - 260 - width
    };
    // div_euclid = división entera con suelo, como `//` de Python.
    let mut y = top + ((bottom - top) - height).div_euclid(2);
    if info.autohide {
        if let Some(m) = info.monitor {
            // Barra oculta: su rect queda casi fuera de pantalla; mantener la tira dentro del monitor.
            y = y.min(m.bottom - height).max(m.top);
        }
    }
    (x, y)
}

/// Origen dentro de la ventana de la barra (para la tira incrustada como hija suya).
/// Se ignora el ajuste de auto-ocultar: la hija se mueve sola con la barra.
pub fn client_origin(info: &TaskbarInfo, size: (i32, i32), margin: i32) -> (i32, i32) {
    let shown = TaskbarInfo { autohide: false, ..*info };
    let (x, y) = compute_origin(&shown, size, margin);
    (x - info.rect.left, y - info.rect.top)
}

/// Interpreta `SystemUsesLightTheme`; sin el valor, Windows usa barra oscura.
pub fn light_from_value(value: Option<u32>) -> bool {
    value == Some(1)
}

/// `TaskbarAl == 0` es alineada a la izquierda; ausente = centrada.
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

    /// Pone el hilo en DPI per-monitor v2 y restaura el contexto anterior al soltarse.
    struct DpiGuard(DPI_AWARENESS_CONTEXT);
    impl DpiGuard {
        fn new() -> Self {
            // SAFETY: llamada simple sin punteros.
            DpiGuard(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
        }
    }
    impl Drop for DpiGuard {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                // SAFETY: restaura el contexto devuelto por la propia llamada anterior.
                unsafe { SetThreadDpiAwarenessContext(self.0) };
            }
        }
    }

    fn tray_hwnd() -> Option<HWND> {
        // SAFETY: cadenas literales terminadas en nulo.
        let h = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()?;
        (!h.0.is_null()).then_some(h)
    }

    fn window_rect(hwnd: HWND) -> Option<Rect> {
        let mut r = RECT::default();
        // SAFETY: r es un RECT válido en la pila.
        unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
        Some(Rect::new(r.left, r.top, r.right, r.bottom))
    }

    fn read_dword(subkey: PCWSTR, name: PCWSTR) -> Option<u32> {
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: data/size apuntan a memoria local válida del tamaño indicado.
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
        // SAFETY: abd inicializado con su tamaño.
        let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) } as u32;
        state & ABS_AUTOHIDE != 0
    }

    fn monitor_rect(hwnd: HWND) -> Option<Rect> {
        // SAFETY: hwnd válido; con NEAREST siempre hay monitor.
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: mi con cbSize correcto.
        if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            return None;
        }
        let r = mi.rcMonitor;
        Some(Rect::new(r.left, r.top, r.right, r.bottom))
    }

    /// Rect (px físicos) de Shell_TrayWnd, alineación y x izquierda de TrayNotifyWnd.
    /// Devuelve `None` si no hay barra de tareas.
    pub fn taskbar_info() -> Option<TaskbarInfo> {
        let _dpi = DpiGuard::new();
        let tb = tray_hwnd()?;
        let rect = window_rect(tb)?;
        // SAFETY: tb es un HWND obtenido hace un instante; cadenas literales.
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

    /// La barra sigue el «modo de Windows» (SystemUsesLightTheme), no el de las apps.
    pub fn taskbar_is_light() -> bool {
        light_from_value(read_dword(
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
        ))
    }

    /// DPI de la ventana `Shell_TrayWnd` (96 = 100 %). Sin barra, 96.
    pub fn taskbar_dpi() -> u32 {
        // GetDpiForWindow depende de la ventana (la barra), no del hilo: sin DpiGuard.
        let Some(tb) = tray_hwnd() else { return 96 };
        // SAFETY: HWND válido.
        match unsafe { GetDpiForWindow(tb) } {
            0 => 96,
            d => d,
        }
    }
}

#[cfg(windows)]
pub use sys::{taskbar_dpi, taskbar_info, taskbar_is_light};

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: Rect = Rect::new(0, 1392, 2560, 1440);
    const M: i32 = DEFAULT_MARGIN;

    #[test]
    fn centered() {
        let i = TaskbarInfo::new(BAR, false, Some(2200));
        assert_eq!(compute_origin(&i, (170, 28), M), (12, 1402));
    }

    #[test]
    fn left_with_tray() {
        let i = TaskbarInfo::new(BAR, true, Some(2200));
        assert_eq!(compute_origin(&i, (170, 28), M), (2018, 1402));
    }

    #[test]
    fn left_without_tray() {
        let i = TaskbarInfo::new(BAR, true, None);
        assert_eq!(compute_origin(&i, (170, 28), M), (2130, 1402));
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
        let (x, y) = compute_origin(&info, (200, 32), M);
        assert!(y == 1080 - 32 && x == 12);
        let shown = TaskbarInfo { rect: Rect::new(0, 1032, 1920, 1080), ..info };
        assert_eq!(compute_origin(&shown, (200, 32), M).1, 1032 + (48 - 32) / 2);
    }

    #[test]
    fn client_origin_is_relative_to_taskbar() {
        let info = TaskbarInfo::new(BAR, false, None);
        assert_eq!(client_origin(&info, (170, 28), M), (12, 10));
        let left = TaskbarInfo::new(BAR, true, Some(2200));
        assert_eq!(client_origin(&left, (170, 28), M), (2018, 10));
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
        assert_eq!(client_origin(&hidden, (170, 28), M), (12, 10));
    }

    #[test]
    fn taskbar_is_light_reads_system_theme() {
        assert!(light_from_value(Some(1)));
        assert!(!light_from_value(Some(0)));
        assert!(!light_from_value(None)); // sin el valor, Windows usa barra oscura
    }

    #[test]
    fn alignment_value() {
        assert!(aligned_left_from_value(Some(0)));
        assert!(!aligned_left_from_value(Some(1)));
        assert!(!aligned_left_from_value(None)); // ausente = centrada
    }
}
