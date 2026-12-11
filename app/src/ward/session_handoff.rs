//! The tabs Ward reopens after it relaunched itself to install an update, or after Windows
//! ended the session (restart, shutdown, sign-out).
//!
//! Upstream session restore is gated on `general.restore_session`, a setting the user owns and
//! which is off in some profiles. With it off nothing is ever snapshotted, so the relaunch that
//! installs an update comes back with one empty window and every tab is gone, agent tabs
//! included. Ward therefore keeps its own one-shot handoff, written right before terminating
//! for an update and independent of that setting: the windows, their tabs, and per tab the
//! working directory, the custom title, the shell and the command that resumes its CLI agent
//! session.
//!
//! The same file is written when Windows ends the session ([`Reason::Shutdown`], see
//! [`crate::ward::session_end`]): the shells of the tabs die one by one after that, every tab
//! a dying shell closes would be saved away, and session restore would bring back only the last
//! ones standing.
//!
//! The file is `<state dir>/ward_session_handoff.json`
//! (`%LOCALAPPDATA%\warp\WarpOss\data` on Windows). Every start reads it and deletes it. An
//! update handoff is reopened only when nothing else restored the session: with
//! `general.restore_session` on, upstream restore has already brought the windows back and the
//! handoff is dropped. A shutdown handoff completes what upstream restore brought back with the
//! tabs it did not, without opening an agent session twice ([`plan`]). A handoff older than its
//! reason allows ([`UPDATE_MAX_AGE_MS`], [`SHUTDOWN_MAX_AGE_MS`]) is ignored.
//!
//! The resume command is run in the reopened tab, exactly as upstream session restore runs it.
//! It comes from Ward's own state directory, which only the user and administrators can write,
//! the same trust the session database already has; unlike a `new_tab` URI it cannot be
//! triggered by a web page, so there is no token check here.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use warp_core::channel::ChannelState;
use warpui::{AppContext, SingletonEntity as _, WindowId};

use crate::app_state::{
    AppState, LeafContents, PaneNodeSnapshot, TabSnapshot, TerminalPaneSnapshot, WindowSnapshot,
    get_app_state,
};
use crate::autoupdate::RelaunchModel;
use crate::pane_group::NewTerminalOptions;
use crate::terminal::ShellLaunchData;
use crate::terminal::general_settings::GeneralSettings;
use crate::ward::chimney::bindings::uuid_hex;
use crate::ward::uri_launch::{self, UriTab};
use crate::workspace::{Workspace, WorkspaceRegistry};

pub const FILE_NAME: &str = "ward_session_handoff.json";

/// Bumped whenever the fields below change meaning; a file of another version is ignored.
/// Added fields keep their default for older files and are ignored by older Ward versions.
const FORMAT_VERSION: u32 = 1;

/// An update handoff this old belongs to an update that never relaunched Ward, so its tabs are
/// not reopened. One day covers an installer that waited for the user before finishing.
const UPDATE_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;

/// A shutdown handoff waits for whenever the PC is on and Ward is started again: after a
/// night, a weekend, a holiday. The first start uses it or drops it, so nothing can make it
/// stale in between; the limit only keeps a start after more than a month from reopening tabs
/// nobody remembers.
const SHUTDOWN_MAX_AGE_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Why the handoff was written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Ward relaunched itself to install an update. A file without a reason is one of these:
    /// they were the only kind before.
    #[default]
    Update,
    /// Windows ended the session: restart, shutdown, sign-out, an update restart of Windows.
    Shutdown,
}

/// What Ward saved before relaunching for an update or before Windows ended the session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Handoff {
    pub version: u32,
    pub reason: Reason,
    /// Unix time of the write, in milliseconds.
    pub written_at_ms: u64,
    /// Version Ward ran before the relaunch; for the log only.
    pub from_version: Option<String>,
    pub windows: Vec<HandoffWindow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HandoffWindow {
    pub active_tab_index: usize,
    pub tabs: Vec<HandoffTab>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HandoffTab {
    /// Title the user gave the tab; without one the reopened tab names itself after its
    /// directory, as a new tab does.
    pub title: Option<String>,
    pub cwd: Option<String>,
    /// The tab's shell as [`uri_launch::find_shell`] looks it up again: `pwsh`, `bash`,
    /// `wsl:Ubuntu`. Without one the tab opens with the user's default shell.
    pub shell: Option<String>,
    /// Command that resumes the tab's CLI agent session (`claude ... --resume <id>`).
    pub resume_command: Option<String>,
    /// UUID (hex) of the terminal pane that stands for the tab. Session restore reopens a pane
    /// under its own UUID, which tells the tabs it brought back.
    pub pane_uuid: Option<String>,
}

impl HandoffTab {
    /// The agent session the tab resumes.
    pub fn session_id(&self) -> Option<&str> {
        self.resume_command
            .as_deref()
            .and_then(crate::ward::claude_launch::resumed_session_id)
    }
}

/// Where reopened tabs go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A window of their own.
    NewWindow,
    /// The window at this index of [`AlreadyOpen::windows`].
    Window(usize),
}

/// Tabs a start opens in one window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reopen {
    pub target: Target,
    /// The tab of `tabs` to activate; `None` keeps the active tab of the window.
    pub active_tab: Option<usize>,
    pub tabs: Vec<HandoffTab>,
}

/// What is open when the handoff is read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlreadyOpen {
    /// Per open window, the UUIDs (hex) of its terminal panes.
    pub windows: Vec<HashSet<String>>,
    /// Agent sessions that already run or are being resumed: those of the panes session restore
    /// brought back and those live agent processes hold.
    pub sessions: HashSet<String>,
}

/// What a start should do with the handoff file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Nothing to reopen: no handoff, an unusable one, or the session is already back.
    Skip,
    /// Open these tabs.
    Open(Vec<Reopen>),
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since_epoch| since_epoch.as_millis() as u64)
        .unwrap_or_default()
}

/// Where the handoff file lives.
pub fn path() -> PathBuf {
    warp_core::paths::state_dir().join(FILE_NAME)
}

/// The terminal pane whose directory and agent session stand for the whole tab: the focused
/// one, otherwise the first one in the layout. A tab without a terminal pane (settings, a
/// notebook) has none.
fn tab_terminal(root: &PaneNodeSnapshot) -> Option<&TerminalPaneSnapshot> {
    let mut terminals = Vec::new();
    visit_terminals(root, &mut terminals);
    terminals
        .iter()
        .find(|(_, focused)| *focused)
        .or(terminals.first())
        .map(|(terminal, _)| *terminal)
}

/// Every terminal pane under `node`, in layout order, with whether it is focused.
fn visit_terminals<'a>(
    node: &'a PaneNodeSnapshot,
    out: &mut Vec<(&'a TerminalPaneSnapshot, bool)>,
) {
    match node {
        PaneNodeSnapshot::Branch(branch) => {
            for (_, child) in &branch.children {
                visit_terminals(child, out);
            }
        }
        PaneNodeSnapshot::Leaf(leaf) => {
            if let LeafContents::Terminal(terminal) = &leaf.contents {
                out.push((terminal, leaf.is_focused));
            }
        }
    }
}

fn window_terminals(window: &WindowSnapshot) -> Vec<&TerminalPaneSnapshot> {
    let mut terminals = Vec::new();
    for tab in &window.tabs {
        visit_terminals(&tab.root, &mut terminals);
    }
    terminals
        .into_iter()
        .map(|(terminal, _)| terminal)
        .collect()
}

fn pane_uuid(terminal: &TerminalPaneSnapshot) -> Option<String> {
    (!terminal.uuid.is_empty()).then(|| uuid_hex(&terminal.uuid))
}

/// The UUIDs (hex) of the window's terminal panes.
pub fn pane_uuids(window: &WindowSnapshot) -> HashSet<String> {
    window_terminals(window)
        .into_iter()
        .filter_map(pane_uuid)
        .collect()
}

/// The agent sessions the panes of `app_state` resume when it is restored.
pub fn agent_sessions(app_state: &AppState) -> HashSet<String> {
    app_state
        .windows
        .iter()
        .flat_map(window_terminals)
        .filter_map(|terminal| terminal.cli_agent_resume_command.as_deref())
        .filter_map(crate::ward::claude_launch::resumed_session_id)
        .map(str::to_owned)
        .collect()
}

/// Name under which [`uri_launch::find_shell`] can look the pane's shell up again.
fn shell_name(launch_data: Option<&ShellLaunchData>) -> Option<String> {
    match launch_data? {
        ShellLaunchData::Executable {
            executable_path, ..
        }
        | ShellLaunchData::MSYS2 {
            executable_path, ..
        } => Some(executable_path.file_stem()?.to_string_lossy().into_owned()),
        ShellLaunchData::WSL { distro } => Some(format!("wsl:{distro}")),
        // Not a shell that can be found by name.
        ShellLaunchData::DockerSandbox { .. } => None,
    }
}

fn tab_handoff(tab: &TabSnapshot) -> HandoffTab {
    let terminal = tab_terminal(&tab.root);
    HandoffTab {
        title: tab.custom_title.clone(),
        cwd: terminal.and_then(|terminal| terminal.cwd.clone()),
        shell: terminal.and_then(|terminal| shell_name(terminal.shell_launch_data.as_ref())),
        resume_command: terminal.and_then(|terminal| terminal.cli_agent_resume_command.clone()),
        pane_uuid: terminal.and_then(pane_uuid),
    }
}

fn window_handoff(window: &WindowSnapshot) -> HandoffWindow {
    HandoffWindow {
        active_tab_index: window.active_tab_index,
        tabs: window.tabs.iter().map(tab_handoff).collect(),
    }
}

/// Reduces the app state to what Ward reopens. The quake window is left out: it is hidden and
/// cannot be recreated as a normal window on Windows.
pub fn from_app_state(
    app_state: &AppState,
    reason: Reason,
    now_ms: u64,
    from_version: Option<String>,
) -> Handoff {
    Handoff {
        version: FORMAT_VERSION,
        reason,
        written_at_ms: now_ms,
        from_version,
        windows: app_state
            .windows
            .iter()
            .filter(|window| !window.quake_mode)
            .map(window_handoff)
            .collect(),
    }
}

fn max_age_ms(reason: Reason) -> u64 {
    match reason {
        Reason::Update => UPDATE_MAX_AGE_MS,
        Reason::Shutdown => SHUTDOWN_MAX_AGE_MS,
    }
}

/// Decides which of the handoff's tabs are opened, given what is already `open`.
///
/// An update handoff is all or nothing: with any window open, upstream session restore brought
/// the session back by itself, and the handoff would duplicate it. A shutdown handoff fills in
/// what upstream restore missed.
pub fn plan(handoff: Option<Handoff>, open: &AlreadyOpen, now_ms: u64) -> Plan {
    let Some(handoff) = handoff else {
        return Plan::Skip;
    };
    if handoff.version != FORMAT_VERSION {
        return Plan::Skip;
    }
    if now_ms.saturating_sub(handoff.written_at_ms) > max_age_ms(handoff.reason) {
        return Plan::Skip;
    }
    let reopen: Vec<Reopen> = match handoff.reason {
        Reason::Update if !open.windows.is_empty() => return Plan::Skip,
        Reason::Update => handoff.windows.into_iter().filter_map(new_window).collect(),
        Reason::Shutdown => complete(handoff.windows, open),
    };
    if reopen.is_empty() {
        Plan::Skip
    } else {
        Plan::Open(reopen)
    }
}

/// All tabs of `window` in a window of their own; `None` for a window without tabs.
pub fn new_window(window: HandoffWindow) -> Option<Reopen> {
    let last = window.tabs.len().checked_sub(1)?;
    Some(Reopen {
        target: Target::NewWindow,
        active_tab: Some(window.active_tab_index.min(last)),
        tabs: window.tabs,
    })
}

/// The tabs of a shutdown handoff that are not open yet.
///
/// A tab is back when its pane is open again; its missing neighbours go into the open window
/// that holds a pane of the same saved window, or into a new one. A tab whose agent session
/// already runs or is being resumed is not opened at all, and of two saved tabs on one session
/// only the first is: a second agent process on a session writes into the same transcript as
/// the first. A tab without a terminal pane cannot be told from the ones already open, so it is
/// reopened only when nothing is open.
fn complete(windows: Vec<HandoffWindow>, open: &AlreadyOpen) -> Vec<Reopen> {
    let is_open = |tab: &HandoffTab| match tab.pane_uuid.as_deref() {
        Some(uuid) => open.windows.iter().any(|panes| panes.contains(uuid)),
        None => !open.windows.is_empty(),
    };
    let mut sessions = open.sessions.clone();
    sessions.extend(
        windows
            .iter()
            .flat_map(|window| &window.tabs)
            .filter(|&tab| is_open(tab))
            .filter_map(HandoffTab::session_id)
            .map(str::to_owned),
    );

    let mut reopen = Vec::new();
    for window in windows {
        let target = window
            .tabs
            .iter()
            .filter_map(|tab| tab.pane_uuid.as_deref())
            .find_map(|uuid| open.windows.iter().position(|panes| panes.contains(uuid)))
            .map_or(Target::NewWindow, Target::Window);
        let mut tabs = Vec::new();
        let mut active_tab = None;
        for (index, tab) in window.tabs.into_iter().enumerate() {
            if is_open(&tab) {
                continue;
            }
            if let Some(session_id) = tab.session_id()
                && !sessions.insert(session_id.to_owned())
            {
                log::info!(
                    "Ward: agent session {session_id} already runs; its tab is not reopened"
                );
                continue;
            }
            if index == window.active_tab_index {
                active_tab = Some(tabs.len());
            }
            tabs.push(tab);
        }
        if tabs.is_empty() {
            continue;
        }
        let active_tab = match target {
            Target::NewWindow => Some(active_tab.unwrap_or(0)),
            Target::Window(_) => None,
        };
        reopen.push(Reopen {
            target,
            active_tab,
            tabs,
        });
    }
    reopen
}

/// Writes the handoff through a temporary file, so a kill mid-write leaves no half a file.
pub fn write(path: &Path, handoff: &Handoff) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let serialized = serde_json::to_string(handoff).map_err(io::Error::other)?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, serialized)?;
    fs::rename(&temp, path)
}

/// Reads the handoff; a missing or unreadable file is no handoff.
pub fn read(path: &Path) -> Option<Handoff> {
    match fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str(&raw) {
            Ok(handoff) => Some(handoff),
            Err(err) => {
                log::warn!("Ward: ignoring an unreadable session handoff: {err}");
                None
            }
        },
        Err(err) => {
            if err.kind() != io::ErrorKind::NotFound {
                log::warn!("Ward: could not read the session handoff: {err}");
            }
            None
        }
    }
}

/// Drops the handoff file: it is good for one start only.
pub fn remove(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => log::warn!("Ward: could not remove the session handoff: {err}"),
    }
}

/// Saves the open tabs when Ward terminates to install an update, so the next start can reopen
/// them. Call first in `on_will_terminate`, while the windows are still around.
pub fn on_will_terminate(ctx: &mut AppContext) {
    if !crate::features::is_fork_oss() || cfg!(target_family = "wasm") {
        return;
    }
    // Only an update relaunch brings Ward back by itself; a plain quit leaves session
    // restoration to the user's `general.restore_session`. Launch modes without the autoupdate
    // models (the CLI) have no relaunch to prepare for.
    if !ctx.has_singleton_model::<RelaunchModel>()
        || !RelaunchModel::as_ref(ctx).is_relaunch_requested()
    {
        return;
    }
    // The tabs saved for the end of the Windows session are the full set; what is left now has
    // lost the tabs of the shells that already died.
    if crate::ward::session_end::is_frozen() {
        log::info!("Ward: Windows is ending the session; keeping the tabs saved for it");
        return;
    }
    let handoff = from_app_state(
        &get_app_state(ctx),
        Reason::Update,
        now_ms(),
        ChannelState::app_version().map(str::to_owned),
    );
    let tabs: usize = handoff.windows.iter().map(|window| window.tabs.len()).sum();
    match write(&path(), &handoff) {
        Ok(()) => log::info!(
            "Ward: saved {tabs} tabs in {} windows for the update relaunch",
            handoff.windows.len()
        ),
        Err(err) => log::warn!("Ward: could not save the tabs of the update relaunch: {err}"),
    }
}

/// Saves the open tabs because Windows is ending the session, while their shells still run.
pub fn save_for_shutdown(ctx: &AppContext) {
    let handoff = from_app_state(
        &get_app_state(ctx),
        Reason::Shutdown,
        now_ms(),
        ChannelState::app_version().map(str::to_owned),
    );
    let tabs: usize = handoff.windows.iter().map(|window| window.tabs.len()).sum();
    match write(&path(), &handoff) {
        Ok(()) => log::info!(
            "Ward: saved {tabs} tabs in {} windows for the end of the Windows session",
            handoff.windows.len()
        ),
        Err(err) => log::warn!("Ward: could not save the tabs for the end of the session: {err}"),
    }
}

/// Drops the tabs saved for an end of the Windows session that was called off.
pub fn drop_shutdown_handoff() {
    drop_shutdown_handoff_at(&path());
}

/// [`drop_shutdown_handoff`] for the file at `path`. A handoff of another reason is not this
/// one's to drop.
fn drop_shutdown_handoff_at(path: &Path) {
    if read(path).is_some_and(|handoff| handoff.reason == Reason::Shutdown) {
        remove(path);
    }
}

/// The agent sessions upstream session restore is resuming from `app_state`; none when it
/// restores nothing.
pub fn restored_agent_sessions(app_state: Option<&AppState>, ctx: &AppContext) -> HashSet<String> {
    match app_state {
        Some(app_state)
            if crate::features::is_fork_oss() && *GeneralSettings::as_ref(ctx).restore_session =>
        {
            agent_sessions(app_state)
        }
        _ => HashSet::new(),
    }
}

/// Reopens the tabs of the handoff: those saved before an update relaunch, or those saved when
/// Windows ended the session that upstream session restore did not bring back.
/// `restored_sessions`: the agent sessions upstream restore resumes ([`restored_agent_sessions`]).
/// Call once at startup, right after upstream session restore and before the fallback empty
/// window is opened.
pub fn restore(restored_sessions: HashSet<String>, ctx: &mut AppContext) {
    if !crate::features::is_fork_oss() || cfg!(target_family = "wasm") {
        return;
    }
    let path = path();
    let handoff = read(&path);
    // Good for one start: a handoff not used now is not used later either.
    remove(&path);
    let Some(handoff) = handoff else {
        return;
    };
    let reason = handoff.reason;
    let window_ids: Vec<WindowId> = ctx.window_ids().collect();
    let mut open = AlreadyOpen {
        windows: window_ids
            .iter()
            .map(|window_id| open_pane_uuids(*window_id, ctx))
            .collect(),
        sessions: restored_sessions,
    };
    if reason == Reason::Shutdown {
        open.sessions
            .extend(crate::terminal::cli_agent_sessions::claude_resume::running_session_ids());
    }
    let Plan::Open(reopen) = plan(Some(handoff), &open, now_ms()) else {
        log::info!("Ward: nothing to reopen from the {reason:?} handoff");
        return;
    };
    let tabs: usize = reopen.iter().map(|item| item.tabs.len()).sum();
    log::info!("Ward: reopening {tabs} tabs saved for the {reason:?} handoff");
    for item in reopen {
        let window_id = match item.target {
            Target::NewWindow => None,
            Target::Window(index) => window_ids.get(index).copied(),
        };
        open_tabs(window_id, item, ctx);
    }
}

fn open_pane_uuids(window_id: WindowId, ctx: &AppContext) -> HashSet<String> {
    WorkspaceRegistry::as_ref(ctx)
        .get(window_id, ctx)
        .map(|workspace| pane_uuids(&workspace.as_ref(ctx).snapshot(window_id, false, ctx)))
        .unwrap_or_default()
}

fn workspace_in(window_id: WindowId, ctx: &AppContext) -> Option<warpui::ViewHandle<Workspace>> {
    ctx.views_of_type::<Workspace>(window_id)
        .and_then(|workspaces| workspaces.into_iter().next())
}

/// Opens the tabs in `window_id`, or in a new window, then activates the tab the plan asks for,
/// or again the one that was active in an existing window.
fn open_tabs(window_id: Option<WindowId>, reopen: Reopen, ctx: &mut AppContext) {
    let was_active = window_id
        .and_then(|window_id| workspace_in(window_id, ctx))
        .map(|workspace| workspace.as_ref(ctx).active_tab_index());
    let mut window_id = window_id;
    for tab in &reopen.tabs {
        let tab = uri_tab(tab, ctx);
        let (opened_in, _) = uri_launch::open_tab_in_window(window_id, tab, ctx);
        window_id = Some(opened_in);
    }
    let (Some(window_id), Some(index)) = (window_id, reopen.active_tab.or(was_active)) else {
        return;
    };
    if let Some(workspace) = workspace_in(window_id, ctx) {
        workspace.update(ctx, |workspace, ctx| {
            workspace.ward_activate_restored_tab(index, ctx);
        });
    }
}

fn uri_tab(tab: &HandoffTab, ctx: &AppContext) -> UriTab {
    let shell = tab
        .shell
        .as_deref()
        .and_then(|name| uri_launch::find_shell(name, ctx));
    // A Codex child thread cannot be resumed; its root session is.
    let command = tab.resume_command.as_deref().map(|command| {
        crate::ward::codex_threads::resume_root_command_here(command)
            .unwrap_or_else(|| command.to_owned())
    });
    // The tab's own session id goes into its environment as well, so that a shell profile hook
    // does not start another conversation in it.
    let env_vars = command
        .as_deref()
        .map(|command| crate::ward::claude_launch::env_vars_for_resume(command, ctx))
        .unwrap_or_default();
    // A directory that is gone (a removed agent worktree) would fail the shell, so the tab
    // opens in the default directory instead.
    let initial_directory = tab
        .cwd
        .as_deref()
        .map(PathBuf::from)
        .filter(|directory| directory.is_dir());
    UriTab {
        options: NewTerminalOptions {
            shell,
            initial_directory,
            env_vars,
            ..Default::default()
        },
        title: tab.title.clone(),
        command,
        ack: None,
    }
}

#[cfg(test)]
#[path = "session_handoff_tests.rs"]
mod tests;
