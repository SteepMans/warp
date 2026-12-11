use super::*;

#[test]
fn the_question_saves_the_tabs_and_freezes_once() {
    assert_eq!(
        steps(SystemSessionEnd::Query, false),
        Steps {
            freeze: true,
            ..Default::default()
        }
    );
    assert_eq!(steps(SystemSessionEnd::Query, true), Steps::default());
}

#[test]
fn an_end_without_the_question_does_what_the_question_would() {
    assert_eq!(
        steps(SystemSessionEnd::Ending, false),
        Steps {
            freeze: true,
            ..Default::default()
        }
    );
    assert_eq!(steps(SystemSessionEnd::Ending, true), Steps::default());
}

#[test]
fn a_called_off_end_thaws() {
    assert_eq!(
        steps(SystemSessionEnd::Cancelled, true),
        Steps {
            thaw: true,
            ..Default::default()
        }
    );
    assert_eq!(steps(SystemSessionEnd::Cancelled, false), Steps::default());
}

#[test]
fn a_freeze_goes_stale_only_without_an_end_in_sight() {
    assert!(!is_stale(
        STALE_AFTER - Duration::from_secs(1),
        false,
        false
    ));
    assert!(is_stale(STALE_AFTER, false, false));
    // Windows still shutting down, or the end already announced: the process is on its way out.
    assert!(!is_stale(STALE_AFTER * 10, false, true));
    assert!(!is_stale(STALE_AFTER * 10, true, false));
}
