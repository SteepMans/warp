use super::*;

#[test]
fn the_question_saves_the_tabs_and_freezes_once() {
    assert_eq!(
        steps(SystemSessionEnd::Query, false, false),
        Steps {
            freeze: true,
            ..Default::default()
        }
    );
    assert_eq!(
        steps(SystemSessionEnd::Query, true, false),
        Steps::default()
    );
}

#[test]
fn the_end_reports_the_agents_and_keeps_the_freeze() {
    assert_eq!(
        steps(SystemSessionEnd::Ending, true, false),
        Steps {
            report_agents: true,
            ..Default::default()
        }
    );
}

#[test]
fn an_end_without_the_question_does_what_the_question_would() {
    assert_eq!(
        steps(SystemSessionEnd::Ending, false, false),
        Steps {
            freeze: true,
            report_agents: true,
            thaw: false,
        }
    );
}

#[test]
fn the_agents_are_reported_once() {
    assert_eq!(
        steps(SystemSessionEnd::Ending, true, true),
        Steps::default()
    );
}

#[test]
fn a_called_off_end_thaws() {
    assert_eq!(
        steps(SystemSessionEnd::Cancelled, true, false),
        Steps {
            thaw: true,
            ..Default::default()
        }
    );
    assert_eq!(
        steps(SystemSessionEnd::Cancelled, false, false),
        Steps::default()
    );
}

#[test]
fn restart_manager_closing_ward_leaves_the_session_alone() {
    for (frozen, ending) in [(false, false), (true, false), (true, true)] {
        assert_eq!(
            steps(SystemSessionEnd::CloseApp, frozen, ending),
            Steps::default()
        );
    }
}

#[test]
fn a_freeze_goes_stale_only_without_an_end_in_sight() {
    assert!(!is_stale(STALE_AFTER - Duration::from_secs(1), None, false));
    assert!(is_stale(STALE_AFTER, None, false));
    // Windows still shutting down: the process is on its way out.
    assert!(!is_stale(STALE_AFTER * 10, None, true));
}

#[test]
fn an_announced_end_holds_the_freeze_only_while_it_may_still_come() {
    let frozen_for = ALIVE_AFTER_END * 2;
    // Windows ends the processes within seconds; the freeze holds well past the usual two
    // minutes once the end was announced.
    assert!(!is_stale(frozen_for, Some(STALE_AFTER), false));
    assert!(!is_stale(
        frozen_for,
        Some(ALIVE_AFTER_END - Duration::from_secs(1)),
        false
    ));
    // Ward outlived the announced end: it thaws rather than stay frozen until it quits.
    assert!(is_stale(frozen_for, Some(ALIVE_AFTER_END), false));
    // Not while Windows is still shutting down.
    assert!(!is_stale(frozen_for, Some(ALIVE_AFTER_END * 10), true));
}
