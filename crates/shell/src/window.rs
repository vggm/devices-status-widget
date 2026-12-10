//! Embedding the strip inside the taskbar and painting it ourselves.
//!
//! As a child of `Shell_TrayWnd`, the strip is covered exactly when the taskbar is
//! and moves along with it. A child layered window can only be painted with
//! `UpdateLayeredWindow` (ULW_ALPHA, no destination position), using a top-down
//! premultiplied 32-bit DIB: that is `push_image`.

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

/// `true` if the HWND is still a live window. When Explorer restarts, the children of the
/// old `Shell_TrayWnd` are destroyed with it: the app must check this and recreate the window.
pub fn is_window(hwnd: HWND) -> bool {
    // SAFETY: harmless query, accepts any HWND value.
    unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

/// Makes the window a child of the taskbar (if it is not one already). Returns the taskbar's hwnd.
///
/// Returns `None` in these cases (it does not distinguish them; use [`is_window`] to tell
/// whether the window died):
/// - there is no `Shell_TrayWnd` (Explorer crashed or restarting);
/// - `hwnd` is no longer a window (destroyed with the old taskbar): it must be recreated;
/// - `SetParent` fails (e.g. incompatible DPI contexts); in that case the window's original
///   style is restored and it stays as it was.
pub fn embed(hwnd: HWND) -> Option<HWND> {
    if !is_window(hwnd) {
        return None;
    }
    // SAFETY: Win32 calls with a checked HWND; failures have no further effect.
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
                SetWindowLongPtrW(hwnd, GWL_STYLE, style); // undo: do not leave it WS_CHILD without a parent
                return None;
            }
        }
        Some(tray)
    }
}
/// Delivers a premultiplied BGRA image (top-down, `width*height*4` bytes) to the
/// layered window without moving it. Returns `false` if anything fails.
pub fn push_image(hwnd: HWND, width: u32, height: u32, bgra_premul: &[u8]) -> bool {
    let Some(len) = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4)) else {
        return false;
    };
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 || bgra_premul.len() != len
    {
        return false;
    }
    // SAFETY: all GDI resources are released at the end; the pointers point to live locals
    // and the copy respects the exact size of the DIB (width*height*4).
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
                biHeight: -(height as i32), // negative = top-down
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

/// Places the strip (taskbar client coordinates) above the other children.
/// Returns `false` on failure (e.g. the window no longer exists).
pub fn place(hwnd: HWND, x: i32, y: i32) -> bool {
    // SAFETY: Win32 call without pointers; with an invalid hwnd it simply fails.
    // HWND_TOP among the taskbar's children: above the XAML layer that draws it.
    unsafe {
        SetWindowPos(hwnd, Some(HWND_TOP), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)
    }
    .is_ok()
}

/// Creates the strip window: layered WS_POPUP, not shown. The window procedure is
/// supplied by the caller. Registering the same class twice is not an error (the first wndproc is kept).
pub fn create_layered_window(class_name: &str, wndproc: WNDPROC) -> windows::core::Result<HWND> {
    let name: Vec<u16> = class_name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `name` lives until after CreateWindowExW; the structures are local.
    unsafe {
        let hinst = GetModuleHandleW(PCWSTR::null())?;
        let wc = WNDCLASSW {
            lpfnWndProc: wndproc,
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        // Class already registered = acceptable; any other failure is an error.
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

    /// Destroys the window on exit, even if the test fails.
    struct Guard(HWND);
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: the window is ours and is created on this same thread.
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
        let hwnd = create_layered_window("DevicesStatusWidgetShellTest", Some(proc)).expect("create window");
        let guard = Guard(hwnd);

        // Semi-transparent 40x20 image: blue premultiplied at alpha 128.
        let (wd, ht) = (40u32, 20u32);
        let px = [0x80u8, 0x20, 0x10, 0x80]; // B,G,R,A premultiplied (<= A)
        let img: Vec<u8> = px.iter().copied().cycle().take((wd * ht * 4) as usize).collect();

        // Wrongly sized or empty data: false, no panic.
        assert!(!push_image(hwnd, wd, ht, &img[..img.len() - 4]));
        assert!(!push_image(hwnd, 0, ht, &[]));

        let tray = embed(hwnd).expect("taskbar");
        // SAFETY: valid hwnd.
        assert_eq!(unsafe { GetParent(hwnd) }.ok(), Some(tray));
        // Embedding again changes nothing.
        assert_eq!(embed(hwnd), Some(tray));

        assert!(push_image(hwnd, wd, ht, &img), "UpdateLayeredWindow failed");
        // Away from a running widget (which sits at x=12 on a centered taskbar): the empty area left of center.
        assert!(place(hwnd, 600, 10));
        assert!(push_image(hwnd, wd, ht, &img), "second delivery after place");
        std::thread::sleep(std::time::Duration::from_millis(300));

        drop(guard);
        assert!(!is_window(hwnd));
        // Dead window: no panic and no effects.
        assert_eq!(embed(hwnd), None);
        assert!(!place(hwnd, 0, 0));
        assert!(!push_image(hwnd, wd, ht, &img));
        // SAFETY: harmless query.
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool(), "the window must be destroyed");
    }

    #[test]
    fn taskbar_queries_are_sane() {
        let info = crate::placement::taskbar_info().expect("taskbar");
        assert!(info.rect.right > info.rect.left && info.rect.bottom > info.rect.top);
        let dpi = crate::placement::taskbar_dpi();
        assert!((96..=480).contains(&dpi));
        println!("{info:?} dpi={dpi} light={}", crate::placement::taskbar_is_light());
    }

    #[test]
    fn taskbar_buttons_are_on_the_taskbar() {
        let info = crate::placement::taskbar_info().expect("taskbar");
        let buttons = crate::placement::taskbar_buttons().expect("UI Automation");
        // At least Start and the tray's clock/notification buttons.
        assert!(buttons.len() >= 2, "{buttons:?}");
        for &(l, r) in &buttons {
            assert!(l < r && l >= info.rect.left && r <= info.rect.right, "{l}..{r} outside {:?}", info.rect);
        }
        println!("{} buttons: {buttons:?}", buttons.len());
    }
}
