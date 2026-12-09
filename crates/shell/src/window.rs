//! Meter la tira dentro de la barra de tareas y pintarla nosotros.
//!
//! Como hija de `Shell_TrayWnd`, la tira queda tapada exactamente cuando la barra
//! lo está y se mueve con ella. Una ventana por capas hija solo se puede pintar con
//! `UpdateLayeredWindow` (ULW_ALPHA, sin posición de destino), con un DIB de 32 bits
//! premultiplicado de arriba abajo: eso es `push_image`.

use windows::core::{w, Error, PCWSTR};
use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, FindWindowW, GetParent, IsWindow, GetWindowLongPtrW, RegisterClassW, SetParent,
    SetWindowLongPtrW, SetWindowPos, UpdateLayeredWindow, GWL_STYLE, HWND_TOP, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_SHOWWINDOW, ULW_ALPHA, WNDCLASSW, WNDPROC, WS_CHILD, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// `true` si el HWND sigue siendo una ventana viva. Al reiniciarse el Explorador las hijas de la
/// antigua `Shell_TrayWnd` se destruyen con ella: la app debe comprobarlo y recrear la ventana.
pub fn is_window(hwnd: HWND) -> bool {
    // SAFETY: consulta inocua, admite cualquier valor de HWND.
    unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

/// Hace la ventana hija de la barra de tareas (si no lo es ya). Devuelve el hwnd de la barra.
///
/// Devuelve `None` en estos casos (no distingue entre ellos; usa [`is_window`] para saber si
/// la ventana murió):
/// - no hay `Shell_TrayWnd` (Explorador caído o reiniciándose);
/// - `hwnd` ya no es una ventana (destruida con la barra antigua): hay que recrearla;
/// - `SetParent` falla (p. ej. contextos DPI incompatibles); en ese caso se restaura el estilo
///   original de la ventana, que queda como estaba.
pub fn embed(hwnd: HWND) -> Option<HWND> {
    if !is_window(hwnd) {
        return None;
    }
    // SAFETY: llamadas Win32 con un HWND comprobado; los fallos no tienen más efecto.
    unsafe {
        let tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        if tray.0.is_null() {
            return None;
        }
        if GetParent(hwnd).ok() != Some(tray) {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let child = ((style as u32 & !WS_POPUP.0) | WS_CHILD.0) as isize;
            SetWindowLongPtrW(hwnd, GWL_STYLE, child);
            if SetParent(hwnd, Some(tray)).is_err() {
                SetWindowLongPtrW(hwnd, GWL_STYLE, style); // deshacer: no dejarla WS_CHILD sin padre
                return None;
            }
        }
        Some(tray)
    }
}
/// Entrega una imagen BGRA premultiplicada (arriba abajo, `width*height*4` bytes) a la
/// ventana por capas, sin moverla. Devuelve `false` si algo falla.
pub fn push_image(hwnd: HWND, width: u32, height: u32, bgra_premul: &[u8]) -> bool {
    let Some(len) = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)) else {
        return false;
    };
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 || bgra_premul.len() != len
    {
        return false;
    }
    // SAFETY: todos los recursos GDI se liberan al final; los punteros apuntan a locales vivos
    // y la copia respeta el tamaño exacto del DIB (width*height*4).
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return false;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            ReleaseDC(None, screen_dc);
            return false;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // negativo = de arriba abajo
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        let mut ok = false;
        if let Ok(dib) = dib {
            if !bits.is_null() {
                std::ptr::copy_nonoverlapping(bgra_premul.as_ptr(), bits as *mut u8, len);
                let old = SelectObject(mem_dc, HGDIOBJ(dib.0));
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let size = SIZE { cx: width as i32, cy: height as i32 };
                let src = POINT { x: 0, y: 0 };
                ok = UpdateLayeredWindow(
                    hwnd,
                    Some(screen_dc),
                    None,
                    Some(&size),
                    Some(mem_dc),
                    Some(&src),
                    windows::Win32::Foundation::COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
                .is_ok();
                SelectObject(mem_dc, old);
            }
            let _ = DeleteObject(HGDIOBJ(dib.0));
        }
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        ok
    }
}

/// Coloca la tira (coordenadas de cliente de la barra) por encima de las demás hijas.
/// Devuelve alse si falla (p. ej. la ventana ya no existe).
pub fn place(hwnd: HWND, x: i32, y: i32) -> bool {
    // SAFETY: llamada Win32 sin punteros; con un hwnd inválido simplemente falla.
    // HWND_TOP entre las hijas de la barra: por encima de la capa XAML que la dibuja.
    unsafe {
        SetWindowPos(hwnd, Some(HWND_TOP), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)
    }
    .is_ok()
}

/// Crea la ventana de la tira: WS_POPUP por capas, sin mostrar. El procedimiento de ventana
/// lo aporta quien llama. Registrar dos veces la misma clase no es un error (se conserva el wndproc de la primera).
pub fn create_layered_window(class_name: &str, wndproc: WNDPROC) -> windows::core::Result<HWND> {
    let name: Vec<u16> = class_name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `name` vive hasta después de CreateWindowExW; las estructuras son locales.
    unsafe {
        let hinst = GetModuleHandleW(PCWSTR::null())?;
        let wc = WNDCLASSW {
            lpfnWndProc: wndproc,
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        // Clase ya registrada = aceptable; cualquier otro fallo es un error.
        if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(Error::from_thread());
        }
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            PCWSTR(name.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, DestroyWindow, IsWindow};

    /// Destruye la ventana al salir, aunque el test falle.
    struct Guard(HWND);
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: la ventana es nuestra y se crea en este mismo hilo.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, wp, lp)
    }

    #[test]
    fn embed_and_push_image() {
        let hwnd = create_layered_window("BateriaBarraShellTest", Some(proc)).expect("crear ventana");
        let guard = Guard(hwnd);

        // Imagen 40x20 semitransparente: azul premultiplicado a alfa 128.
        let (wd, ht) = (40u32, 20u32);
        let px = [0x80u8, 0x20, 0x10, 0x80]; // B,G,R,A premultiplicado (<= A)
        let img: Vec<u8> = px.iter().copied().cycle().take((wd * ht * 4) as usize).collect();

        // Datos mal dimensionados o vacíos: false, sin pánico.
        assert!(!push_image(hwnd, wd, ht, &img[..img.len() - 4]));
        assert!(!push_image(hwnd, 0, ht, &[]));

        let tray = embed(hwnd).expect("barra de tareas");
        // SAFETY: hwnd válido.
        assert_eq!(unsafe { GetParent(hwnd) }.ok(), Some(tray));
        // Incrustar otra vez no cambia nada.
        assert_eq!(embed(hwnd), Some(tray));

        assert!(push_image(hwnd, wd, ht, &img), "UpdateLayeredWindow falló");
        // Lejos de la tira real de Python (que va en x=12): la zona vacía a la izquierda del centro.
        assert!(place(hwnd, 600, 10));
        assert!(push_image(hwnd, wd, ht, &img), "segunda entrega tras place");
        std::thread::sleep(std::time::Duration::from_millis(300));

        drop(guard);
        assert!(!is_window(hwnd));
        // Ventana muerta: nada de pánico ni efectos.
        assert_eq!(embed(hwnd), None);
        assert!(!place(hwnd, 0, 0));
        assert!(!push_image(hwnd, wd, ht, &img));
        // SAFETY: consulta inocua.
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool(), "la ventana debe destruirse");
    }

    #[test]
    fn taskbar_queries_are_sane() {
        let info = crate::placement::taskbar_info().expect("barra");
        assert!(info.rect.right > info.rect.left && info.rect.bottom > info.rect.top);
        let dpi = crate::placement::taskbar_dpi();
        assert!((96..=480).contains(&dpi));
        println!("{info:?} dpi={dpi} light={}", crate::placement::taskbar_is_light());
    }
}
