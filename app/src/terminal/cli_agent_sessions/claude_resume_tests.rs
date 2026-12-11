use super::*;

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn resume(args: &[&str], shell_type: Option<ShellType>) -> String {
    let argv = argv(args);
    let args = claude_args_from_argv(&argv).expect("claude executable in argv");
    build_resume_command(args, "5da63d55-1deb-4bf3-ae66-a25a95d2a1b6", shell_type)
}

#[test]
fn keeps_launch_flags_and_drops_prompt() {
    assert_eq!(
        resume(
            &[
                r"C:\Users\me\.local\bin\claude.exe",
                "--remote-control",
                "hassle. dup-currency",
                "--dangerously-skip-permissions",
                "--model",
                "claude-opus-5-5",
                "Fix the bug\nwith a long prompt",
            ],
            Some(ShellType::PowerShell),
        ),
        "claude --remote-control 'hassle. dup-currency' --dangerously-skip-permissions \
         --model claude-opus-5-5 --resume 5da63d55-1deb-4bf3-ae66-a25a95d2a1b6"
    );
}

#[test]
fn stops_at_double_dash() {
    assert_eq!(
        resume(
            &[
                "/usr/bin/claude",
                "--remote-control",
                "it's mine",
                "--",
                "--model looks like a flag but is the prompt",
            ],
            Some(ShellType::Bash),
        ),
        r"claude --remote-control 'it'\''s mine' --resume 5da63d55-1deb-4bf3-ae66-a25a95d2a1b6"
    );
}

#[test]
fn replaces_previous_resume_and_continue() {
    assert_eq!(
        resume(
            &[
                "claude",
                "--resume",
                "0022af3c-f160-428b-8225-ba464c02cd76",
                "-c",
                "--permission-mode=plan",
                "--session-id",
                "abc",
            ],
            None,
        ),
        "claude --permission-mode plan --resume 5da63d55-1deb-4bf3-ae66-a25a95d2a1b6"
    );
}

#[test]
fn remote_control_without_name() {
    assert_eq!(
        resume(&["claude", "--remote-control", "--verbose"], None),
        "claude --remote-control --verbose --resume 5da63d55-1deb-4bf3-ae66-a25a95d2a1b6"
    );
}

#[test]
fn skips_node_interpreter() {
    assert_eq!(
        resume(
            &[
                "node",
                "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js",
                "--model",
                "sonnet",
            ],
            None,
        ),
        "claude --model sonnet --resume 5da63d55-1deb-4bf3-ae66-a25a95d2a1b6"
    );
}

#[test]
fn reads_session_id_from_resume_command() {
    assert_eq!(
        session_id_from_resume_command(
            "claude --model sonnet --resume 5da63d55-1deb-4bf3-ae66-a25a95d2a1b6"
        ),
        Some("5da63d55-1deb-4bf3-ae66-a25a95d2a1b6")
    );
    assert_eq!(
        session_id_from_resume_command("codex resume 5da63d55-1deb-4bf3-ae66-a25a95d2a1b6"),
        None
    );
}

/// `procStart` of a process started 0.12 s after `PROC_START_SECS` (Unix time).
const PROC_START: &str = "134404736001234567";
const PROC_START_SECS: u64 = 1_796_000_000;

#[test]
fn reads_the_start_claude_code_records_for_its_process() {
    assert_eq!(
        proc_start_unix_secs(&serde_json::json!(PROC_START)),
        Some(PROC_START_SECS)
    );
    assert_eq!(
        proc_start_unix_secs(&serde_json::json!(134_404_736_001_234_567_u64)),
        Some(PROC_START_SECS)
    );
    assert_eq!(proc_start_unix_secs(&serde_json::json!("not a time")), None);
    // Before the Unix epoch: not the start of a running process.
    assert_eq!(proc_start_unix_secs(&serde_json::json!("1")), None);
    assert_eq!(proc_start_unix_secs(&serde_json::Value::Null), None);
}

#[test]
fn a_registry_entry_reads_with_its_start_or_without() {
    let entry: SessionRegistryEntry = serde_json::from_str(
        r#"{"pid":16156,"sessionId":"abc","procStart":"134404736001234567","kind":"interactive"}"#,
    )
    .expect("an entry with a start");
    assert_eq!(
        entry.proc_start.as_ref().and_then(proc_start_unix_secs),
        Some(PROC_START_SECS)
    );
    let older: SessionRegistryEntry =
        serde_json::from_str(r#"{"sessionId":"abc"}"#).expect("an entry without a start");
    assert!(older.proc_start.is_none());
}

#[test]
fn the_process_that_wrote_the_entry_holds_its_session() {
    // The process table has whole seconds.
    assert!(is_registered_process(
        Some(PROC_START_SECS),
        PROC_START_SECS
    ));
    assert!(is_registered_process(
        Some(PROC_START_SECS),
        PROC_START_SECS + 2
    ));
    assert!(is_registered_process(
        Some(PROC_START_SECS),
        PROC_START_SECS - 2
    ));
}

#[test]
fn a_process_that_got_the_pid_later_does_not_hold_the_session() {
    // The entry of a process that died with the machine; a Claude Code started after the
    // restart got its pid.
    assert!(!is_registered_process(
        Some(PROC_START_SECS),
        PROC_START_SECS + 3_600
    ));
    assert!(!is_registered_process(
        Some(PROC_START_SECS),
        PROC_START_SECS + 3
    ));
    assert!(!is_registered_process(
        Some(PROC_START_SECS),
        PROC_START_SECS - 3
    ));
}

#[test]
fn an_entry_stands_when_a_start_is_not_known() {
    assert!(is_registered_process(None, PROC_START_SECS));
    assert!(is_registered_process(Some(PROC_START_SECS), 0));
}
