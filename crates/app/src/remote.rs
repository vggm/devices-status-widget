//! Finding, stopping and signalling a running widget from another process.
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{
    OpenMutexW, OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    SYNCHRONIZATION_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowExW, GetWindowThreadProcessId, PostMessageW, HWND_MESSAGE,
};

use crate::host;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// True if a mutex with that name exists (some process holds it).
pub fn is_running_named(mutex: &str) -> bool {
    let name = wide(mutex);
    // SAFETY: `name` is NUL-terminated and lives for the call; the handle is closed right away.
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// True if the widget's single-instance mutex exists.
pub fn is_running() -> bool {
    is_running_named(host::MUTEX_NAME)
}

/// The message-only window of that class, if any.
pub fn find_window_in(class: &str) -> Option<HWND> {
    let name = wide(class);
    // SAFETY: `name` is NUL-terminated and lives for the call.
    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, PCWSTR(name.as_ptr()), PCWSTR::null()).ok() }
}

/// The running widget's message window.
pub fn find_window() -> Option<HWND> {
    find_window_in(host::MSG_CLASS)
}

fn post_to(class: &str, msg: u32) -> bool {
    match find_window_in(class) {
        // SAFETY: if the window vanishes meanwhile, PostMessage just fails.
        Some(hwnd) => unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)).is_ok() },
        None => false,
    }
}

fn post_picker_to(class: &str) -> bool {
    post_to(class, host::WM_REMOTE_PICKER)
}

/// Asks the running widget to open its device picker; false if there is no widget window.
/// First lets the widget's process take the foreground, or Windows would open the picker behind
/// whatever the user is looking at.
pub fn open_picker_in_running() -> bool {
    if let Some(hwnd) = find_window() {
        let mut pid = 0u32;
        // SAFETY: `pid` is a valid out pointer for the call.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if thread != 0 && pid != 0 {
            // SAFETY: plain call; a failure only means the picker may open behind other windows.
            unsafe {
                let _ = AllowSetForegroundWindow(pid);
            }
        }
    }
    post_picker_to(host::MSG_CLASS)
}

/// Owned process handle, closed on drop.
struct Proc(HANDLE);

impl Drop for Proc {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcess and is only closed here.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn wait_exit(p: &Proc, wait: Duration) -> bool {
    let ms = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: valid process handle with SYNCHRONIZE access.
    unsafe { WaitForSingleObject(p.0, ms) == WAIT_OBJECT_0 }
}

/// Stops the running widget: asks it to quit (`WM_REMOTE_QUIT`), waits `grace`, and if it is still
/// alive (an old version ignores the message) terminates exactly that process and waits `kill_wait`.
pub fn stop_running(grace: Duration, kill_wait: Duration) -> Result<(), String> {
    let mut hwnd = find_window();
    if hwnd.is_none() {
        if !is_running() {
            return Ok(());
        }
        // The mutex exists but the window does not (yet): give it time to appear.
        let t0 = Instant::now();
        while hwnd.is_none() && t0.elapsed() < grace {
            std::thread::sleep(Duration::from_millis(50));
            hwnd = find_window();
        }
    }
    let Some(hwnd) = hwnd else {
        return Err("the widget is running but its window was not found".to_string());
    };

    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out pointer for the call.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if thread == 0 || pid == 0 {
        // The window went away between the lookup and now: it is exiting by itself.
        return Ok(());
    }
    // SAFETY: plain call; the handle is owned by `Proc`.
    let proc = match unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) } {
        Ok(h) => Proc(h),
        Err(e) => return Err(format!("could not open the widget process {pid}: {e}")),
    };

    // SAFETY: if the window vanishes meanwhile, PostMessage just fails.
    unsafe {
        let _ = PostMessageW(Some(hwnd), host::WM_REMOTE_QUIT, WPARAM(0), LPARAM(0));
    }
    if wait_exit(&proc, grace) {
        return Ok(());
    }
    // SAFETY: valid handle with PROCESS_TERMINATE access: kills exactly the process we found.
    if let Err(e) = unsafe { TerminateProcess(proc.0, 1) } {
        return Err(format!("could not terminate the widget process {pid}: {e}"));
    }
    if wait_exit(&proc, kill_wait) {
        Ok(())
    } else {
        Err(format!("the widget process {pid} did not exit"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host;
    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE};

    #[test]
    fn finds_and_posts_to_test_window() {
        let class = "DevicesStatusWidgetMsgTest";
        assert!(find_window_in(class).is_none());
        let hwnd = host::create_message_window(class).expect("message window");
        assert_eq!(find_window_in(class), Some(hwnd));

        // Same posting path as `open_picker_in_running`, aimed at the test class.
        assert!(post_picker_to(class));
        let mut msg = MSG::default();
        let got = unsafe { PeekMessageW(&mut msg, Some(hwnd), host::WM_REMOTE_PICKER, host::WM_REMOTE_PICKER, PM_REMOVE) };
        assert!(got.as_bool(), "WM_REMOTE_PICKER did not arrive");

        host::destroy_window(hwnd);
        assert!(find_window_in(class).is_none());
        assert!(!post_picker_to(class));
        assert!(!is_running_named("DevicesStatusWidget_TestMutex_none"));
    }

    #[test]
    fn is_running_sees_a_held_mutex() {
        let name = "DevicesStatusWidget_TestMutex_held";
        assert!(!is_running_named(name));
        let guard = host::acquire_single_instance(name).expect("mutex");
        assert!(is_running_named(name));
        drop(guard);
        assert!(!is_running_named(name));
    }
}
