//! Windows ending the session (restart, shutdown, sign-out, an update restart of Windows)
//! while Ward is open.
//!
//! Windows asks every top-level window whether the session may end, tells it that it ends, and
//! shuts the processes down. The consoles and shells of Ward's tabs and the agents in them go
//! one by one, and Ward, still running, would close every tab whose shell died and save the
//! session each time: the next start would restore only the last tabs standing. So the question
//! is taken as the end:
//!
//! - the tabs and the commands that resume their agents go into the handoff file
//!   ([`session_handoff::save_for_shutdown`]) while the shells still run;
//! - Ward freezes ([`is_frozen`]): the session in `warp.sqlite` is not saved again, the block
//!   history of closed panes is not deleted, the handoff is not replaced, and the agents worker
//!   leaves its sessions as they are instead of ending them for their agents dying;
//! - when the session does end, the worker saves its sessions and reports them as it does before
//!   an update relaunch;
//! - an end that is called off thaws all of it and drops the handoff. Windows does not always
//!   say so, so a freeze that sees neither the end nor a shutdown in progress for
//!   [`STALE_AFTER`] thaws by itself, and so does one Ward outlives by [`ALIVE_AFTER_END`] after
//!   Windows said the session ends, with no shutdown in progress.
//!
//! A shutdown in progress (`SM_SHUTTINGDOWN`) also freezes saving, should the messages come late
//! or not at all.
//!
//! Restart Manager sends the same messages to close Ward for an installer that needs a file Ward
//! holds ([`SystemSessionEnd::CloseApp`]). That is not the end of the session: the shells live on,
//! and Ward does not freeze.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use warpui::r#async::Timer;
use warpui::platform::app::SystemSessionEnd;
use warpui::{AppContext, Entity, ModelContext, SingletonEntity};

use crate::ward::session_handoff;

/// Unix time in milliseconds of the freeze; 0 while Ward runs as usual.
static FROZEN_AT_MS: AtomicU64 = AtomicU64::new(0);
/// Unix time in milliseconds of the first word from Windows that the session ends; 0 before
/// it. The process may go any moment after it.
static ENDED_AT_MS: AtomicU64 = AtomicU64::new(0);

/// A freeze that saw neither the end of the session nor a shutdown in progress for this long
/// belongs to an end that was called off without word.
const STALE_AFTER: Duration = Duration::from_secs(2 * 60);

/// Windows ends the processes within seconds of saying the session ends. Ward still running
/// this long after it, with no shutdown in progress, was not ended, and a freeze kept for it
/// would stop saving the session and keep the agents worker suspended until Ward quits.
const ALIVE_AFTER_END: Duration = Duration::from_secs(5 * 60);

/// How often a freeze checks whether it went stale.
const STALE_CHECK_EVERY: Duration = Duration::from_secs(15);

/// Owns the timer of a freeze. Registered in the OSS build on Windows.
pub struct SessionEndModel;

impl Entity for SessionEndModel {
    type Event = ();
}

impl SingletonEntity for SessionEndModel {}

pub fn init(ctx: &mut AppContext) {
    if !crate::features::is_fork_oss() || !cfg!(windows) {
        return;
    }
    ctx.add_singleton_model(|_| SessionEndModel);
}

type Callback = Box<dyn FnMut(SystemSessionEnd, &mut AppContext)>;

/// The app callback for the end of the Windows session; only the OSS build listens for it.
pub fn callback() -> Option<Callback> {
    (crate::features::is_fork_oss() && cfg!(windows))
        .then(|| Box::new(on_system_session_end) as Callback)
}

/// Whether the session state on disk is to be left as it is: Windows is ending the session.
pub fn is_frozen() -> bool {
    FROZEN_AT_MS.load(Ordering::SeqCst) != 0
        || (crate::features::is_fork_oss() && system_is_shutting_down())
}

#[cfg(windows)]
fn system_is_shutting_down() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
    // SAFETY: a plain query without pointers.
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

#[cfg(not(windows))]
fn system_is_shutting_down() -> bool {
    false
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since_epoch| since_epoch.as_millis() as u64)
        .unwrap_or_default()
}

/// What Ward does about one message of Windows.
#[derive(Debug, Default, PartialEq, Eq)]
struct Steps {
    /// Save the tabs to the handoff and freeze.
    freeze: bool,
    /// Save the agents worker's sessions and report them, as before an update relaunch.
    report_agents: bool,
    /// Thaw and drop the handoff of this end.
    thaw: bool,
}

fn steps(event: SystemSessionEnd, frozen: bool, ending: bool) -> Steps {
    match event {
        SystemSessionEnd::Query => Steps {
            freeze: !frozen,
            ..Default::default()
        },
        // A forced end may come without the question; it then does what the question would.
        SystemSessionEnd::Ending => Steps {
            freeze: !frozen,
            report_agents: !ending,
            thaw: false,
        },
        SystemSessionEnd::Cancelled => Steps {
            thaw: frozen,
            ..Default::default()
        },
        // Restart Manager closes Ward for an installer: nothing of the session is at stake, and
        // a freeze would outlive the request whenever Ward stays open.
        SystemSessionEnd::CloseApp => Steps::default(),
    }
}

/// Whether a freeze outlived the end it was for: one frozen for `frozen_for` that heard
/// `ended_for` ago that the session ends, if it did. Never while Windows is shutting down.
fn is_stale(frozen_for: Duration, ended_for: Option<Duration>, shutting_down: bool) -> bool {
    if shutting_down {
        return false;
    }
    match ended_for {
        Some(ended_for) => ended_for >= ALIVE_AFTER_END,
        None => frozen_for >= STALE_AFTER,
    }
}

/// How long ago Windows said the session ends, if it did.
fn ended_for(now_ms: u64) -> Option<Duration> {
    match ENDED_AT_MS.load(Ordering::SeqCst) {
        0 => None,
        ended_at => Some(Duration::from_millis(now_ms.saturating_sub(ended_at))),
    }
}

fn on_system_session_end(event: SystemSessionEnd, ctx: &mut AppContext) {
    if !ctx.has_singleton_model::<SessionEndModel>() {
        return;
    }
    let steps = steps(
        event,
        FROZEN_AT_MS.load(Ordering::SeqCst) != 0,
        ENDED_AT_MS.load(Ordering::SeqCst) != 0,
    );
    if steps.freeze {
        freeze(ctx);
    }
    if event == SystemSessionEnd::Ending {
        // The first word counts: a repeated one does not put the safety net off.
        let _ =
            ENDED_AT_MS.compare_exchange(0, now_ms().max(1), Ordering::SeqCst, Ordering::SeqCst);
    }
    if steps.report_agents {
        crate::ward::agents::on_will_terminate(ctx);
    }
    if steps.thaw {
        thaw(ctx);
    }
}

fn freeze(ctx: &mut AppContext) {
    session_handoff::save_for_shutdown(ctx);
    let frozen_at = now_ms().max(1);
    FROZEN_AT_MS.store(frozen_at, Ordering::SeqCst);
    crate::ward::agents::suspend(true, ctx);
    log::info!("Ward: Windows is ending the session; the session on disk is frozen");
    SessionEndModel::handle(ctx).update(ctx, |_, ctx| schedule_stale_check(frozen_at, ctx));
}

fn thaw(ctx: &mut AppContext) {
    FROZEN_AT_MS.store(0, Ordering::SeqCst);
    ENDED_AT_MS.store(0, Ordering::SeqCst);
    session_handoff::drop_shutdown_handoff();
    crate::ward::agents::suspend(false, ctx);
    log::info!("Ward: the end of the Windows session was called off; the session is saved again");
    // Whatever changed while the session was frozen.
    ctx.dispatch_global_action("workspace:save_app", &());
}

/// Checks the freeze of `frozen_at` until it is thawed or replaced by another one.
fn schedule_stale_check(frozen_at: u64, ctx: &mut ModelContext<SessionEndModel>) {
    ctx.spawn(
        async {
            Timer::after(STALE_CHECK_EVERY).await;
        },
        move |_, _, ctx| {
            if FROZEN_AT_MS.load(Ordering::SeqCst) != frozen_at {
                return;
            }
            let now = now_ms();
            let frozen_for = Duration::from_millis(now.saturating_sub(frozen_at));
            let ended_for = ended_for(now);
            if !is_stale(frozen_for, ended_for, system_is_shutting_down()) {
                schedule_stale_check(frozen_at, ctx);
                return;
            }
            match ended_for {
                Some(ended_for) => log::warn!(
                    "Ward: Windows said the session ends, yet Ward still runs {}s later with no \
                     shutdown in progress; thawing",
                    ended_for.as_secs()
                ),
                None => log::info!("Ward: Windows asked to end the session but never did"),
            }
            thaw(ctx);
        },
    );
}

#[cfg(test)]
#[path = "session_end_tests.rs"]
mod tests;
