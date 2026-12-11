use super::*;
use crate::app_state::{BranchSnapshot, LeafSnapshot, PaneFlex, SplitDirection};
use crate::tab::SelectedTabColor;
use crate::terminal::shell::ShellType;

fn terminal_leaf(cwd: Option<&str>, resume: Option<&str>, focused: bool) -> PaneNodeSnapshot {
    pane_leaf(&[], cwd, resume, focused)
}

fn pane_leaf(
    uuid: &[u8],
    cwd: Option<&str>,
    resume: Option<&str>,
    focused: bool,
) -> PaneNodeSnapshot {
    PaneNodeSnapshot::Leaf(LeafSnapshot {
        is_focused: focused,
        custom_vertical_tabs_title: None,
        contents: LeafContents::Terminal(TerminalPaneSnapshot {
            uuid: uuid.to_vec(),
            cwd: cwd.map(str::to_owned),
            shell_launch_data: None,
            is_active: focused,
            is_read_only: false,
            input_config: None,
            llm_model_override: None,
            active_profile_id: None,
            conversation_ids_to_restore: Vec::new(),
            active_conversation_id: None,
            cli_agent_resume_command: resume.map(str::to_owned),
        }),
    })
}

/// A leaf that is not a terminal, so it carries neither a directory nor an agent session.
fn editor_leaf() -> PaneNodeSnapshot {
    PaneNodeSnapshot::Leaf(LeafSnapshot {
        is_focused: true,
        custom_vertical_tabs_title: None,
        contents: LeafContents::CustomRouterEditor,
    })
}

fn branch(children: Vec<PaneNodeSnapshot>) -> PaneNodeSnapshot {
    PaneNodeSnapshot::Branch(BranchSnapshot {
        direction: SplitDirection::Vertical,
        children: children
            .into_iter()
            .map(|child| (PaneFlex(1.), child))
            .collect(),
    })
}

fn tab(title: Option<&str>, root: PaneNodeSnapshot) -> TabSnapshot {
    TabSnapshot {
        custom_title: title.map(str::to_owned),
        root,
        default_directory_color: None,
        selected_color: SelectedTabColor::default(),
        left_panel: None,
        right_panel: None,
        group_id: None,
        pinned: false,
    }
}

fn window(tabs: Vec<TabSnapshot>, active_tab_index: usize, quake_mode: bool) -> WindowSnapshot {
    WindowSnapshot {
        tabs,
        active_tab_index,
        team_uid: None,
        bounds: None,
        fullscreen_state: Default::default(),
        quake_mode,
        universal_search_width: None,
        warp_ai_width: None,
        voltron_width: None,
        warp_drive_index_width: None,
        left_panel_open: false,
        vertical_tabs_panel_open: false,
        left_panel_width: None,
        right_panel_width: None,
        agent_management_filters: None,
        tab_groups: Vec::new(),
    }
}

fn app_state(windows: Vec<WindowSnapshot>) -> AppState {
    AppState {
        windows,
        active_window_index: Some(0),
        block_lists: Default::default(),
        running_mcp_servers: Vec::new(),
    }
}

fn handoff_tab(cwd: &str) -> HandoffTab {
    HandoffTab {
        title: None,
        cwd: Some(cwd.to_owned()),
        shell: None,
        resume_command: None,
        pane_uuid: None,
    }
}

/// A tab of a shutdown handoff: its pane `uuid` and, with a `session`, a Claude Code agent.
fn agent_tab(uuid: &str, session: Option<&str>) -> HandoffTab {
    HandoffTab {
        title: Some(format!("tab {uuid}")),
        cwd: Some(format!("C:\\work\\{uuid}")),
        shell: Some("pwsh".to_owned()),
        resume_command: session.map(|session| {
            format!(
                "claude --remote-control 'psn' --dangerously-skip-permissions --resume {session}"
            )
        }),
        pane_uuid: Some(uuid.to_owned()),
    }
}

fn saved(windows: Vec<HandoffWindow>, written_at_ms: u64) -> Handoff {
    Handoff {
        version: FORMAT_VERSION,
        reason: Reason::Update,
        written_at_ms,
        from_version: Some("v1".to_owned()),
        windows,
    }
}

fn saved_at_shutdown(windows: Vec<HandoffWindow>, written_at_ms: u64) -> Handoff {
    Handoff {
        reason: Reason::Shutdown,
        ..saved(windows, written_at_ms)
    }
}

fn nothing_open() -> AlreadyOpen {
    AlreadyOpen::default()
}

/// Windows open with these pane UUIDs, and no agent session known to run.
fn open_panes(windows: &[&[&str]]) -> AlreadyOpen {
    AlreadyOpen {
        windows: windows
            .iter()
            .map(|panes| panes.iter().map(|uuid| (*uuid).to_owned()).collect())
            .collect(),
        sessions: HashSet::new(),
    }
}

fn in_new_windows(windows: Vec<HandoffWindow>) -> Plan {
    Plan::Open(windows.into_iter().filter_map(new_window).collect())
}

#[test]
fn the_focused_pane_stands_for_a_split_tab() {
    let root = branch(vec![
        terminal_leaf(Some("/first"), None, false),
        terminal_leaf(Some("/focused"), Some("claude --resume abc"), true),
    ]);
    let terminal = tab_terminal(&root).expect("the tab has terminals");
    assert_eq!(terminal.cwd.as_deref(), Some("/focused"));
    assert_eq!(
        terminal.cli_agent_resume_command.as_deref(),
        Some("claude --resume abc")
    );
}

#[test]
fn without_a_focused_pane_the_first_one_stands_for_the_tab() {
    let root = branch(vec![
        terminal_leaf(Some("/first"), None, false),
        terminal_leaf(Some("/second"), None, false),
    ]);
    let terminal = tab_terminal(&root).expect("the tab has terminals");
    assert_eq!(terminal.cwd.as_deref(), Some("/first"));
}

#[test]
fn a_tab_without_a_terminal_has_nothing_to_hand_off() {
    assert!(tab_terminal(&editor_leaf()).is_none());
    assert!(tab_terminal(&branch(vec![editor_leaf()])).is_none());
}

#[test]
fn the_handoff_keeps_titles_directories_and_resume_commands() {
    let state = app_state(vec![window(
        vec![
            tab(
                Some("psn. brain-manager-bot"),
                terminal_leaf(
                    Some("C:\\work\\other\\brain-manager-bot"),
                    Some("claude --resume abc"),
                    true,
                ),
            ),
            tab(None, terminal_leaf(Some("C:\\work\\hassle"), None, false)),
        ],
        1,
        false,
    )]);

    let handoff = from_app_state(&state, Reason::Update, 1_000, Some("v1".to_owned()));

    assert_eq!(handoff.version, FORMAT_VERSION);
    assert_eq!(handoff.reason, Reason::Update);
    assert_eq!(handoff.written_at_ms, 1_000);
    assert_eq!(handoff.windows.len(), 1);
    assert_eq!(handoff.windows[0].active_tab_index, 1);
    assert_eq!(
        handoff.windows[0].tabs,
        vec![
            HandoffTab {
                title: Some("psn. brain-manager-bot".to_owned()),
                cwd: Some("C:\\work\\other\\brain-manager-bot".to_owned()),
                shell: None,
                resume_command: Some("claude --resume abc".to_owned()),
                pane_uuid: None,
            },
            HandoffTab {
                title: None,
                cwd: Some("C:\\work\\hassle".to_owned()),
                shell: None,
                resume_command: None,
                pane_uuid: None,
            },
        ]
    );
}

#[test]
fn the_quake_window_is_not_handed_off() {
    let quake = vec![tab(None, terminal_leaf(Some("/quake"), None, true))];
    let normal = vec![tab(None, terminal_leaf(Some("/normal"), None, true))];
    let state = app_state(vec![window(quake, 0, true), window(normal, 0, false)]);

    let handoff = from_app_state(&state, Reason::Update, 0, None);

    assert_eq!(handoff.windows.len(), 1);
    assert_eq!(handoff.windows[0].tabs[0].cwd.as_deref(), Some("/normal"));
}

#[test]
fn a_shell_is_handed_off_under_a_name_that_can_be_looked_up() {
    assert_eq!(
        shell_name(Some(&ShellLaunchData::Executable {
            executable_path: PathBuf::from("C:\\Users\\steep\\pwsh.exe"),
            shell_type: ShellType::PowerShell,
        }))
        .as_deref(),
        Some("pwsh")
    );
    assert_eq!(
        shell_name(Some(&ShellLaunchData::WSL {
            distro: "Ubuntu".to_owned(),
        }))
        .as_deref(),
        Some("wsl:Ubuntu")
    );
    assert_eq!(
        shell_name(Some(&ShellLaunchData::DockerSandbox {
            sbx_path: PathBuf::from("/usr/bin/sbx"),
            base_image: None,
        })),
        None
    );
    assert_eq!(shell_name(None), None);
}

#[test]
fn tabs_are_reopened_when_nothing_else_restored_the_session() {
    let handoff = saved(
        vec![HandoffWindow {
            active_tab_index: 1,
            tabs: vec![handoff_tab("/first"), handoff_tab("/second")],
        }],
        1_000,
    );

    let plan = plan(Some(handoff.clone()), &nothing_open(), 2_000);

    assert_eq!(
        plan,
        Plan::Open(vec![Reopen {
            target: Target::NewWindow,
            active_tab: Some(1),
            tabs: handoff.windows[0].tabs.clone(),
        }])
    );
}

#[test]
fn restored_windows_win_over_the_handoff() {
    let handoff = saved(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![handoff_tab("/first")],
        }],
        1_000,
    );

    assert_eq!(
        plan(Some(handoff), &open_panes(&[&["other"]]), 2_000),
        Plan::Skip
    );
}

#[test]
fn nothing_is_reopened_without_a_handoff() {
    assert_eq!(plan(None, &nothing_open(), 2_000), Plan::Skip);
}

#[test]
fn a_handoff_of_an_update_that_never_came_back_is_ignored() {
    let handoff = saved(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![handoff_tab("/first")],
        }],
        1_000,
    );

    assert_eq!(
        plan(
            Some(handoff.clone()),
            &nothing_open(),
            1_000 + UPDATE_MAX_AGE_MS
        ),
        in_new_windows(handoff.windows.clone())
    );
    assert_eq!(
        plan(
            Some(handoff),
            &nothing_open(),
            1_000 + UPDATE_MAX_AGE_MS + 1
        ),
        Plan::Skip
    );
}

#[test]
fn a_handoff_of_another_format_is_ignored() {
    let mut handoff = saved(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![handoff_tab("/first")],
        }],
        1_000,
    );
    handoff.version = FORMAT_VERSION + 1;

    assert_eq!(plan(Some(handoff), &nothing_open(), 2_000), Plan::Skip);
}

#[test]
fn windows_without_tabs_are_dropped() {
    let handoff = saved(
        vec![
            HandoffWindow {
                active_tab_index: 0,
                tabs: Vec::new(),
            },
            HandoffWindow {
                active_tab_index: 0,
                tabs: vec![handoff_tab("/first")],
            },
        ],
        1_000,
    );

    let Plan::Open(windows) = plan(Some(handoff), &nothing_open(), 2_000) else {
        panic!("the second window should be reopened");
    };
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].tabs, vec![handoff_tab("/first")]);

    let empty = saved(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: Vec::new(),
        }],
        1_000,
    );
    assert_eq!(plan(Some(empty), &nothing_open(), 2_000), Plan::Skip);
}

#[test]
fn an_active_tab_index_past_the_end_is_clamped() {
    let handoff = saved(
        vec![HandoffWindow {
            active_tab_index: 7,
            tabs: vec![handoff_tab("/first"), handoff_tab("/second")],
        }],
        1_000,
    );

    let Plan::Open(windows) = plan(Some(handoff), &nothing_open(), 2_000) else {
        panic!("the window should be reopened");
    };
    assert_eq!(windows[0].active_tab, Some(1));
}

#[test]
fn the_handoff_survives_a_write_and_a_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join(FILE_NAME);
    let handoff = saved(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![HandoffTab {
                title: Some("psn".to_owned()),
                cwd: Some("C:\\work".to_owned()),
                shell: Some("pwsh".to_owned()),
                resume_command: Some("claude --resume abc".to_owned()),
                pane_uuid: Some("0a1b".to_owned()),
            }],
        }],
        1_000,
    );

    write(&path, &handoff).expect("the handoff should be written");
    assert_eq!(read(&path), Some(handoff));
}

#[test]
fn a_missing_or_broken_handoff_reads_as_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);

    assert_eq!(read(&path), None);

    fs::write(&path, "{ not json").unwrap();
    assert_eq!(read(&path), None);
}

#[test]
fn removing_the_handoff_twice_is_fine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    fs::write(&path, "{}").unwrap();

    remove(&path);
    assert!(!path.exists());
    remove(&path);
}

#[test]
fn each_tab_remembers_the_pane_that_stands_for_it() {
    let state = app_state(vec![window(
        vec![
            tab(
                None,
                branch(vec![
                    pane_leaf(&[0x0a], Some("/first"), None, false),
                    pane_leaf(&[0x1b, 0x2c], Some("/focused"), None, true),
                ]),
            ),
            tab(None, editor_leaf()),
        ],
        0,
        false,
    )]);

    let handoff = from_app_state(&state, Reason::Shutdown, 1_000, None);

    assert_eq!(handoff.reason, Reason::Shutdown);
    assert_eq!(
        handoff.windows[0].tabs[0].pane_uuid.as_deref(),
        Some("1b2c")
    );
    assert_eq!(handoff.windows[0].tabs[1].pane_uuid, None);
    assert_eq!(
        pane_uuids(&state.windows[0]),
        HashSet::from(["0a".to_owned(), "1b2c".to_owned()])
    );
}

#[test]
fn the_sessions_restore_resumes_come_from_every_pane() {
    let state = app_state(vec![window(
        vec![
            tab(
                None,
                branch(vec![
                    terminal_leaf(Some("/a"), Some("claude --model opus --resume abc"), false),
                    terminal_leaf(Some("/b"), None, true),
                ]),
            ),
            tab(
                None,
                terminal_leaf(
                    Some("/c"),
                    Some("codex resume 019a0000-0000-7000-8000-000000000001"),
                    true,
                ),
            ),
        ],
        0,
        false,
    )]);

    assert_eq!(
        agent_sessions(&state),
        HashSet::from([
            "abc".to_owned(),
            "019a0000-0000-7000-8000-000000000001".to_owned()
        ])
    );
}

#[test]
fn a_handoff_without_a_reason_is_one_of_an_update() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    fs::write(
        &path,
        r#"{"version":1,"written_at_ms":5,"windows":[{"active_tab_index":0,"tabs":[{"cwd":"/a"}]}]}"#,
    )
    .unwrap();

    let handoff = read(&path).expect("an older handoff still reads");

    assert_eq!(handoff.reason, Reason::Update);
    assert_eq!(handoff.windows[0].tabs, vec![handoff_tab("/a")]);
}

#[test]
fn a_shutdown_handoff_survives_a_write_and_a_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let handoff = saved_at_shutdown(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![agent_tab("0a", Some("abc"))],
        }],
        1_000,
    );

    write(&path, &handoff).unwrap();

    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains(r#""reason":"shutdown""#)
    );
    assert_eq!(read(&path), Some(handoff));
}

#[test]
fn after_a_shutdown_only_the_tabs_restore_missed_are_reopened() {
    // Eleven tabs before the restart; the session restore of the next start brought back one.
    let tabs: Vec<HandoffTab> = (0..11)
        .map(|index| agent_tab(&format!("p{index}"), Some(&format!("s{index}"))))
        .collect();
    let handoff = saved_at_shutdown(
        vec![HandoffWindow {
            active_tab_index: 3,
            tabs: tabs.clone(),
        }],
        1_000,
    );
    let mut open = open_panes(&[&["p10"]]);
    open.sessions.insert("s10".to_owned());

    let plan = plan(Some(handoff), &open, 2_000);

    assert_eq!(
        plan,
        Plan::Open(vec![Reopen {
            target: Target::Window(0),
            active_tab: None,
            tabs: tabs[..10].to_vec(),
        }])
    );
}

#[test]
fn after_a_shutdown_without_session_restore_every_tab_comes_back() {
    let handoff = saved_at_shutdown(
        vec![
            HandoffWindow {
                active_tab_index: 1,
                tabs: vec![agent_tab("a", Some("s1")), handoff_tab("/settings")],
            },
            HandoffWindow {
                active_tab_index: 0,
                tabs: vec![agent_tab("b", None)],
            },
        ],
        1_000,
    );

    assert_eq!(
        plan(Some(handoff.clone()), &nothing_open(), 2_000),
        in_new_windows(handoff.windows)
    );
}

#[test]
fn a_shutdown_handoff_with_every_tab_back_reopens_nothing() {
    let handoff = saved_at_shutdown(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![agent_tab("a", Some("s1")), agent_tab("b", None)],
        }],
        1_000,
    );

    assert_eq!(
        plan(Some(handoff), &open_panes(&[&["a", "b", "c"]]), 2_000),
        Plan::Skip
    );
}

#[test]
fn a_tab_whose_agent_session_already_runs_is_not_reopened() {
    let handoff = saved_at_shutdown(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![
                agent_tab("a", Some("restored-elsewhere")),
                agent_tab("b", Some("live-process")),
                agent_tab("c", Some("missing")),
            ],
        }],
        1_000,
    );
    let mut open = open_panes(&[&["x"]]);
    open.sessions.insert("restored-elsewhere".to_owned());
    open.sessions.insert("live-process".to_owned());

    let Plan::Open(reopen) = plan(Some(handoff), &open, 2_000) else {
        panic!("the tab of the missing session should be reopened");
    };

    assert_eq!(reopen.len(), 1);
    assert_eq!(reopen[0].tabs, vec![agent_tab("c", Some("missing"))]);
}

#[test]
fn two_saved_tabs_on_one_session_open_it_once() {
    let handoff = saved_at_shutdown(
        vec![
            HandoffWindow {
                active_tab_index: 0,
                tabs: vec![agent_tab("a", Some("same")), agent_tab("b", Some("same"))],
            },
            HandoffWindow {
                active_tab_index: 0,
                tabs: vec![agent_tab("c", Some("same"))],
            },
        ],
        1_000,
    );

    let Plan::Open(reopen) = plan(Some(handoff), &nothing_open(), 2_000) else {
        panic!("the first tab of the session should be reopened");
    };

    assert_eq!(reopen.len(), 1);
    assert_eq!(reopen[0].tabs, vec![agent_tab("a", Some("same"))]);
}

#[test]
fn a_tab_that_is_back_keeps_its_session_from_a_tab_saved_before_it() {
    let handoff = saved_at_shutdown(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![agent_tab("a", Some("same")), agent_tab("b", Some("same"))],
        }],
        1_000,
    );

    assert_eq!(
        plan(Some(handoff), &open_panes(&[&["b"]]), 2_000),
        Plan::Skip
    );
}

#[test]
fn missing_tabs_join_the_window_of_their_neighbours_or_get_their_own() {
    let handoff = saved_at_shutdown(
        vec![
            HandoffWindow {
                active_tab_index: 0,
                tabs: vec![agent_tab("a", None), agent_tab("b", None)],
            },
            HandoffWindow {
                active_tab_index: 1,
                tabs: vec![agent_tab("c", None), agent_tab("d", None)],
            },
        ],
        1_000,
    );
    // The second open window holds the first saved window's pane.
    let open = open_panes(&[&["other"], &["a"]]);

    assert_eq!(
        plan(Some(handoff), &open, 2_000),
        Plan::Open(vec![
            Reopen {
                target: Target::Window(1),
                active_tab: None,
                tabs: vec![agent_tab("b", None)],
            },
            Reopen {
                target: Target::NewWindow,
                active_tab: Some(1),
                tabs: vec![agent_tab("c", None), agent_tab("d", None)],
            },
        ])
    );
}

#[test]
fn a_new_window_activates_the_saved_active_tab_when_it_is_reopened() {
    let handoff = saved_at_shutdown(
        vec![HandoffWindow {
            active_tab_index: 2,
            tabs: vec![
                agent_tab("a", Some("running")),
                agent_tab("b", None),
                agent_tab("c", None),
            ],
        }],
        1_000,
    );
    let mut open = nothing_open();
    open.sessions.insert("running".to_owned());

    let Plan::Open(reopen) = plan(Some(handoff.clone()), &open, 2_000) else {
        panic!("two tabs should be reopened");
    };
    // "c" is the second of the reopened tabs.
    assert_eq!(reopen[0].active_tab, Some(1));

    open.sessions.clear();
    open.sessions.insert("x".to_owned());
    let mut gone_active = handoff;
    gone_active.windows[0].active_tab_index = 0;
    gone_active.windows[0].tabs[0] = agent_tab("a", Some("x"));
    let Plan::Open(reopen) = plan(Some(gone_active), &open, 2_000) else {
        panic!("two tabs should be reopened");
    };
    // The saved active tab is not reopened: the first one is active.
    assert_eq!(reopen[0].active_tab, Some(0));
}

#[test]
fn tabs_without_a_terminal_are_not_reopened_next_to_restored_ones() {
    let mut settings = handoff_tab("/settings");
    settings.cwd = None;
    let handoff = saved_at_shutdown(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![agent_tab("a", None), settings, agent_tab("b", None)],
        }],
        1_000,
    );

    let Plan::Open(reopen) = plan(Some(handoff), &open_panes(&[&["a"]]), 2_000) else {
        panic!("the missing terminal tab should be reopened");
    };

    assert_eq!(reopen[0].tabs, vec![agent_tab("b", None)]);
}

#[test]
fn a_shutdown_handoff_outlives_a_long_weekend_but_not_a_month() {
    let handoff = saved_at_shutdown(
        vec![HandoffWindow {
            active_tab_index: 0,
            tabs: vec![agent_tab("a", Some("s"))],
        }],
        1_000,
    );
    let four_days = 4 * 24 * 60 * 60 * 1000;

    assert!(matches!(
        plan(Some(handoff.clone()), &nothing_open(), 1_000 + four_days),
        Plan::Open(_)
    ));
    assert!(matches!(
        plan(
            Some(handoff.clone()),
            &nothing_open(),
            1_000 + SHUTDOWN_MAX_AGE_MS
        ),
        Plan::Open(_)
    ));
    assert_eq!(
        plan(
            Some(handoff),
            &nothing_open(),
            1_000 + SHUTDOWN_MAX_AGE_MS + 1
        ),
        Plan::Skip
    );
}

#[test]
fn only_a_shutdown_handoff_is_dropped_when_the_shutdown_is_called_off() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let window = HandoffWindow {
        active_tab_index: 0,
        tabs: vec![agent_tab("a", None)],
    };

    write(&path, &saved(vec![window.clone()], 1_000)).unwrap();
    drop_shutdown_handoff_at(&path);
    assert!(path.exists());

    write(&path, &saved_at_shutdown(vec![window], 1_000)).unwrap();
    drop_shutdown_handoff_at(&path);
    assert!(!path.exists());
}

#[test]
fn a_tab_knows_the_session_it_resumes() {
    assert_eq!(agent_tab("a", Some("abc")).session_id(), Some("abc"));
    assert_eq!(agent_tab("a", None).session_id(), None);
    let codex = HandoffTab {
        resume_command: Some("codex resume 019a0000-0000-7000-8000-000000000001".to_owned()),
        ..handoff_tab("/a")
    };
    assert_eq!(
        codex.session_id(),
        Some("019a0000-0000-7000-8000-000000000001")
    );
}
