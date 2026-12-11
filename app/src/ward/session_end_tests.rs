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
