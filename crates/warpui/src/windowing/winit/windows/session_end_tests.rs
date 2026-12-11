use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;

use super::*;

/// `ENDSESSION_LOGOFF`: sign-out rather than a restart or a shutdown.
const ENDSESSION_LOGOFF: isize = 0x8000_0000;
/// `ENDSESSION_CRITICAL`: Windows ends the session whatever the apps answer.
const ENDSESSION_CRITICAL: isize = 0x4000_0000;

fn message(message: u32, wparam: usize, lparam: isize) -> Option<SystemSessionEnd> {
    session_end_of(message, WPARAM(wparam), LPARAM(lparam))
}

#[test]
fn a_restart_or_a_shutdown_is_an_end_of_the_session() {
    assert_eq!(
        message(WM_QUERYENDSESSION, 0, 0),
        Some(SystemSessionEnd::Query)
    );
    assert_eq!(message(WM_ENDSESSION, 1, 0), Some(SystemSessionEnd::Ending));
    assert_eq!(
        message(WM_ENDSESSION, 0, 0),
        Some(SystemSessionEnd::Cancelled)
    );
}

#[test]
fn a_sign_out_and_a_forced_end_are_ends_of_the_session_too() {
    assert_eq!(
        message(WM_QUERYENDSESSION, 0, ENDSESSION_LOGOFF),
        Some(SystemSessionEnd::Query)
    );
    assert_eq!(
        message(WM_ENDSESSION, 1, ENDSESSION_CRITICAL),
        Some(SystemSessionEnd::Ending)
    );
}

#[test]
fn restart_manager_closing_the_app_is_not_an_end_of_the_session() {
    let close_app = ENDSESSION_CLOSEAPP as isize;
    assert_eq!(
        message(WM_QUERYENDSESSION, 0, close_app),
        Some(SystemSessionEnd::CloseApp)
    );
    assert_eq!(
        message(WM_ENDSESSION, 1, close_app),
        Some(SystemSessionEnd::CloseApp)
    );
    assert_eq!(
        message(WM_ENDSESSION, 0, close_app),
        Some(SystemSessionEnd::CloseApp)
    );
    assert_eq!(
        message(WM_QUERYENDSESSION, 0, close_app | ENDSESSION_CRITICAL),
        Some(SystemSessionEnd::CloseApp)
    );
}

#[test]
fn other_messages_are_left_to_windows() {
    assert_eq!(message(WM_CLOSE, 0, 0), None);
}
