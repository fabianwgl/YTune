// macOS: AppKit wants every window and web view on the main thread, and tao builds one event loop per
// process (a second one after the first is dropped is not supported). So on macOS the process's main
// thread runs a host loop for its whole life (`host_main`), the usual code (service loop, play test)
// runs on a worker thread, and players are created and driven through the host with messages.
// Without a running host there is no player (the TUI's own main thread is the terminal).
use super::{Emit, PCmd};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::time::Duration;
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tao::platform::run_return::EventLoopExtRunReturn;

pub(super) const NO_HOST: &str = "the web player is not available on this platform yet (browse-only)";

pub(super) enum HostMsg {
    /// A new player on the shared profile `dir`; `ready` gets the result once it exists.
    Create { id: u64, dir: PathBuf, emit: Emit, ready: Sender<Result<(), String>> },
    /// A command for one player; `Shutdown` also removes it (window and web view are dropped).
    Cmd(u64, PCmd),
    /// The worker is done: close everything and return `code` from `host_main`.
    Exit(i32),
}

static HOST: OnceLock<EventLoopProxy<HostMsg>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn post(m: HostMsg) -> bool {
    HOST.get().map(|p| p.send_event(m).is_ok()).unwrap_or(false)
}

/// Runs `work` on a worker thread while this (main) thread hosts the players; returns `work`'s exit
/// code. Call it once, from `main`, before anything that may start a player.
pub fn host_main(work: impl FnOnce() -> i32 + Send + 'static) -> i32 {
    if HOST.get().is_some() {
        // one event loop per process: a second host runs the work without players
        return work();
    }
    let mut el = EventLoopBuilder::<HostMsg>::with_user_event().build();
    // no Dock icon and no menu bar, and never take the focus from the terminal (the sign-in window
    // asks for it itself)
    el.set_activation_policy(ActivationPolicy::Accessory);
    el.set_activate_ignoring_other_apps(false);
    let proxy = el.create_proxy();
    let _ = HOST.set(proxy.clone());
    let spawned = std::thread::Builder::new().name("ytune-main-work".into()).spawn(move || {
        let code = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or(101);
        let _ = proxy.send_event(HostMsg::Exit(code));
    });
    if let Err(e) = spawned {
        eprintln!("worker thread: {e}");
        return 1;
    }
    let mut players: HashMap<u64, Player> = HashMap::new();
    let (mut code, mut exiting) = (0, false);
    el.run_return(|event, target, cf| {
        *cf = ControlFlow::Wait;
        if let Event::UserEvent(m) = event {
            match m {
                // the loop is closing (later messages of the same batch still arrive): no new players
                HostMsg::Create { ready, .. } if exiting => {
                    let _ = ready.send(Err("player host is gone".into()));
                }
                HostMsg::Create { id, dir, emit, ready } => match Player::new(id, dir, emit, target) {
                    // the caller gave up waiting: drop the player rather than keep one nobody drives
                    Ok(p) => {
                        if ready.send(Ok(())).is_ok() {
                            players.insert(id, p);
                        }
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                    }
                },
                HostMsg::Cmd(id, c) => {
                    let keep = players.get_mut(&id).map(|p| p.handle(c, target)).unwrap_or(true);
                    if !keep {
                        players.remove(&id);
                    }
                }
                HostMsg::Exit(c) => {
                    players.clear();
                    code = c;
                    exiting = true;
                    *cf = ControlFlow::Exit;
                }
            }
        }
    });
    code
}

/// The `player::start` backend: asks the host for a player and returns its command sink. Fails when no
/// host runs in this process, or when called on the main thread (the host could never answer).
pub(super) fn spawn(dir: PathBuf, emit: Emit) -> Result<Box<dyn Fn(PCmd) -> bool + Send>, String> {
    if HOST.get().is_none() {
        return Err(NO_HOST.into());
    }
    if objc2::MainThreadMarker::new().is_some() {
        return Err("player must be started off the main thread on macOS".into());
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = std::sync::mpsc::channel();
    if !post(HostMsg::Create { id, dir, emit, ready: tx }) {
        return Err("player host is gone".into());
    }
    rx.recv_timeout(Duration::from_secs(30)).map_err(|e| format!("player host: {e}"))??;
    Ok(Box::new(move |c| post(HostMsg::Cmd(id, c))))
}

/// One hidden player (filled in by the backend items that follow).
struct Player {
    _id: u64,
    _dir: PathBuf,
    _emit: Emit,
}

impl Player {
    fn new(id: u64, dir: PathBuf, emit: Emit, _target: &EventLoopWindowTarget<HostMsg>) -> Result<Player, String> {
        let _ = (id, dir, emit);
        Err(NO_HOST.into())
    }

    /// Runs one command; false = this player is finished (dropped by the host).
    fn handle(&mut self, cmd: PCmd, _target: &EventLoopWindowTarget<HostMsg>) -> bool {
        !matches!(cmd, PCmd::Shutdown)
    }
}
