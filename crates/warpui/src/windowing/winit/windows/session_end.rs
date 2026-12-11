//! Hears Windows end the user's session: sign-out, restart, shutdown, an update restart.
//!
//! Windows asks every top-level window with `WM_QUERYENDSESSION` and then tells it with
//! `WM_ENDSESSION`. winit's windows leave both to `DefWindowProc`, and a message-only window
//! (`HWND_MESSAGE`) never receives them, so a hidden top-level window of its own listens and
//! calls [`crate::platform::app::AppCallbacks::on_system_session_end`] right from its window
//! procedure, before Windows goes on with the shutdown.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::SetProcessShutdownParameters;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, ENDSESSION_CLOSEAPP, RegisterClassW, WM_ENDSESSION,
    WM_QUERYENDSESSION, WNDCLASSW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};
use winit::event_loop::EventLoopProxy;

use crate::platform::app::{AppCallbackDispatcher, SystemSessionEnd};
use crate::windowing::winit::app::CustomEvent;

const CLASS_NAME: PCWSTR = w!("WarpUISessionEndListener");

/// Windows ends the session process by process, from the highest shutdown level down, and every
/// process starts at 0x280: the consoles and shells of the app's terminals and the programs in
/// them too. The top of the range applications may use puts this process first, so it hears of
/// the end while they still run.
const SHUTDOWN_LEVEL: u32 = 0x3FF;

thread_local! {
    static CALLBACKS: RefCell<Option<AppCallbackDispatcher>> = const { RefCell::new(None) };
    static PROXY: RefCell<Option<EventLoopProxy<CustomEvent>>> = const { RefCell::new(None) };
}

/// The hidden window; it lives as long as the event loop.
pub struct SessionEndListener {
    _hwnd: HWND,
}

/// Creates the listening window on the current thread, the thread of the event loop.
/// `callbacks` carries only [`crate::platform::app::AppCallbacks::on_system_session_end`].
pub fn listen_for_session_end(
    callbacks: AppCallbackDispatcher,
    proxy: EventLoopProxy<CustomEvent>,
) -> anyhow::Result<SessionEndListener> {
    // SAFETY: plain Win32 calls with a static class name and a window procedure that lives for
    // the whole program.
    let hwnd = unsafe {
        if let Err(err) = SetProcessShutdownParameters(SHUTDOWN_LEVEL, 0) {
            log::warn!("Could not move the app up the shutdown order: {err:?}");
        }
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread().into());
        }
        // Not WS_VISIBLE: the window is never shown; a tool window would stay off the taskbar
        // and Alt+Tab even if it were.
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!(""),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?
    };
    CALLBACKS.set(Some(callbacks));
    PROXY.set(Some(proxy));
    Ok(SessionEndListener { _hwnd: hwnd })
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(event) = session_end_of(message, wparam, lparam) else {
        // SAFETY: the arguments are the ones Windows passed in.
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };
    deliver(event);
    // The app never holds the session up, nor Restart Manager: yes to the question, and
    // `WM_ENDSESSION` is answered with 0.
    LRESULT((message == WM_QUERYENDSESSION).into())
}

/// What a message of the window procedure says about the end of the session; `None` for any
/// other message. Restart Manager sends the same two messages to close the app, with
/// `ENDSESSION_CLOSEAPP` in `lparam`; the session goes on then.
fn session_end_of(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<SystemSessionEnd> {
    // The flags are the low 32 bits.
    let close_app = (lparam.0 as u32) & ENDSESSION_CLOSEAPP != 0;
    match message {
        WM_QUERYENDSESSION | WM_ENDSESSION if close_app => Some(SystemSessionEnd::CloseApp),
        WM_QUERYENDSESSION => Some(SystemSessionEnd::Query),
        WM_ENDSESSION if wparam.0 != 0 => Some(SystemSessionEnd::Ending),
        WM_ENDSESSION => Some(SystemSessionEnd::Cancelled),
        _ => None,
    }
}

/// Calls the app now. The window procedure also runs inside nested message loops (a modal loop
/// or a COM call in the middle of an app callback), where the app cannot be borrowed; then the
/// event goes through the event loop and is delivered when the app is back there.
fn deliver(event: SystemSessionEnd) {
    let delivered = CALLBACKS.with(|callbacks| {
        let Ok(mut callbacks) = callbacks.try_borrow_mut() else {
            return false;
        };
        let Some(callbacks) = callbacks.as_mut() else {
            return true;
        };
        if !callbacks.can_borrow_mut() {
            return false;
        }
        // A panic must not unwind into Windows through `extern "system"`, which would abort
        // the process in the middle of the session end.
        if catch_unwind(AssertUnwindSafe(|| callbacks.system_session_end(event))).is_err() {
            log::error!("The session end callback panicked on {event:?}");
        }
        true
    });
    if delivered {
        return;
    }
    log::warn!("Windows session end {event:?} came while the app was busy; delivering it later");
    PROXY.with_borrow(|proxy| {
        if let Some(proxy) = proxy {
            let _ = proxy.send_event(CustomEvent::SystemSessionEnd(event));
        }
    });
}

/// Delivers an event [`deliver`] had to put off. Called from the event loop, where the app is
/// free; still busy, the event is dropped rather than sent around again.
pub fn deliver_postponed_session_end(event: SystemSessionEnd) {
    CALLBACKS.with(|callbacks| {
        let Ok(mut callbacks) = callbacks.try_borrow_mut() else {
            log::warn!("Dropping the postponed Windows session end {event:?}");
            return;
        };
        if let Some(callbacks) = callbacks.as_mut()
            && callbacks.can_borrow_mut()
        {
            callbacks.system_session_end(event);
        }
    });
}

#[cfg(test)]
#[path = "session_end_tests.rs"]
mod tests;
