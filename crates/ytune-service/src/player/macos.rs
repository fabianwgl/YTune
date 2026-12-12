// macOS: AppKit wants every window and web view on the main thread, and tao builds one event loop per
// process (a second one after the first is dropped is not supported). So on macOS the process's main
// thread runs a host loop for its whole life (`host_main`), the usual code (service loop, play test)
// runs on a worker thread, and players are created and driven through the host with messages.
// Without a running host there is no player (the TUI's own main thread is the terminal).
use super::{bridge_cmd, Emit, PCmd};
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use serde_json::json;
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::{Window, WindowBuilder};
use wry::{BackgroundThrottlingPolicy, WebView, WebViewBuilder, WebViewBuilderExtDarwin};

/// No `yt-time` for this long from a page that was playing: its web process hangs.
const HANG: Duration = Duration::from_secs(10);
/// At most one hang report this often (the player's whole life, across rebuilds): should `yt-time`
/// come slower than `HANG` for another reason, the view is not rebuilt over and over.
const HANG_AGAIN: Duration = Duration::from_secs(60);

pub(super) const NO_HOST: &str = "the web player is not available on this platform yet (browse-only)";
const BRIDGE_JS: &str = ytune_core::player::BRIDGE_JS;
const LEAN_CSS: &str = ytune_core::player::LEAN_CSS;
/// WKWebView's own user agent names no browser, and YouTube Music answers it with its "browser not
/// supported" page: present the engine as the Safari of this macOS (the fixed parts are what Safari
/// itself sends).
fn safari_ua() -> String {
    let major = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion().majorVersion;
    // Safari 17 came with macOS 14 and 18 with 15; since macOS 26 both share the number (a build made
    // with an older SDK may be told 16 on macOS 26)
    let safari = match major {
        ..=15 => major + 3,
        16..=25 => 26,
        _ => major,
    };
    format!("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/{safari}.0 Safari/605.1.15")
}
/// The consent page YouTube shows a profile that never answered its cookie question (in some
/// regions, signed out) cannot be clicked in a hidden player: answer it with its own "Reject all"
/// form (the one with `set_eom=true`; "Accept all" also sends `set_ytc`/`set_apyt`). At most twice per
/// session, so a changed page cannot loop.
const CONSENT_JS: &str = r#"if (location.host === 'consent.youtube.com') addEventListener('DOMContentLoaded', () => {
  const tries = +(sessionStorage.getItem('ytl-consent') || 0);
  if (tries >= 2) return;
  const f = [...document.querySelectorAll('form')].find(f => f.querySelector('input[name="set_eom"][value="true"]') && !f.querySelector('input[name="set_apyt"],input[name="set_ytc"]'));
  const b = f && f.querySelector('button,input[type="submit"]');
  if (!b) return;
  sessionStorage.setItem('ytl-consent', String(tries + 1));
  b.click();
});"#;
/// Where the player window lives: off every screen, but shown.
const OFF_SCREEN: f64 = -4000.0;
/// Test runs (YTUNE_TEST_MUTE=1): the page's player stays muted, through its own API (so the page
/// reports it), and every media element too.
const TEST_MUTE_JS: &str = "setInterval(() => { const p = document.getElementById('movie_player'); if (p && p.mute && p.isMuted && !p.isMuted()) p.mute(); document.querySelectorAll('video,audio').forEach(v => { v.muted = true; }); }, 250);";

pub(super) enum HostMsg {
    /// A new player on the shared profile `dir`; `ready` gets the result once it exists.
    Create { id: u64, dir: PathBuf, emit: Emit, ready: Sender<Result<(), String>> },
    /// A command for one player; `Shutdown` also removes it (window and web view are dropped).
    Cmd(u64, PCmd),
    /// The skip button's place, as the page of view `gen` reported it (`SkipAd` asks for it): click
    /// it there, unless the view was rebuilt meanwhile.
    SkipAt { id: u64, gen: u64, at: serde_json::Value },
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
                HostMsg::SkipAt { id, gen, at } => {
                    if let Some(p) = players.get(&id) {
                        p.click_skip(gen, &at);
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
        // while players live, wake at least once a second for the hang watchdog
        if !exiting && !players.is_empty() {
            players.values().for_each(Player::watch);
            *cf = ControlFlow::WaitUntil(Instant::now() + Duration::from_secs(1));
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

/// WebKit ignores wry's data folder on macOS, so each data folder gets its own website data store,
/// named by a stable hash of the folder path (FNV-1a: the same id with every Rust version, so the
/// sign-in survives updates, and a throwaway data folder never sees the real sign-in).
fn store_id(dir: &Path) -> [u8; 16] {
    // the canonical path: another spelling of the same folder (/var vs /private/var) keeps its store
    let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let path = real.to_string_lossy();
    let mut id = [0u8; 16];
    for (i, basis) in [0xcbf2_9ce4_8422_2325u64, 0x8422_2325_cbf2_9ce4].into_iter().enumerate() {
        let h = path.bytes().fold(basis, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
        id[i * 8..i * 8 + 8].copy_from_slice(&h.to_be_bytes());
    }
    // the layout of a version 4 UUID (WebKit takes the 16 bytes as an NSUUID)
    id[6] = (id[6] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    id
}

/// Test runs keep their data folder under the temp folder: they get a non-persistent store, so nothing
/// of theirs stays in WebKit's own folders.
fn under_temp(dir: &Path) -> bool {
    let _ = std::fs::create_dir_all(dir);
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(dir).starts_with(real(&std::env::temp_dir()))
}

/// A page nobody sees gets its timers slowed to once a second and more over time, and the bridge
/// then reports every ~4 s instead of every second. wry's `with_background_throttling` covers only
/// how the web content process is scheduled (throttled or suspended), so these WebKit preferences
/// (private, hence looked up first and skipped where missing) turn the rest off: timer throttling of
/// hidden pages, its growth, and process suppression.
fn no_hidden_throttling(wv: &WebView) {
    use objc2::runtime::{AnyObject, Sel};
    use objc2::{msg_send, sel};
    use wry::WebViewExtMacOS;
    let wk = wv.webview();
    // SAFETY: `configuration` and `preferences` are public WKWebView/WKWebViewConfiguration getters
    // returning objects (the configuration is a copy, but it shares the web view's WKPreferences, and
    // WebKit applies changes to the live page). Each setter takes one BOOL in the WebKit versions
    // checked and is only sent after respondsToSelector:, which checks the name, not the signature.
    unsafe {
        let cfg: Retained<AnyObject> = msg_send![&*wk, configuration];
        let prefs: Retained<AnyObject> = msg_send![&*cfg, preferences];
        let has = |s: Sel| -> bool {
            let ok: bool = msg_send![&*prefs, respondsToSelector: s];
            if !ok {
                // then the page reports less often; the hang watchdog must know why
                ytune_core::log::log("player", json!({ "ev": "webkit-pref-missing", "sel": s.name().to_string_lossy() }));
            }
            ok
        };
        if has(sel!(_setHiddenPageDOMTimerThrottlingEnabled:)) {
            let _: () = msg_send![&*prefs, _setHiddenPageDOMTimerThrottlingEnabled: false];
        }
        if has(sel!(_setHiddenPageDOMTimerThrottlingAutoIncreases:)) {
            let _: () = msg_send![&*prefs, _setHiddenPageDOMTimerThrottlingAutoIncreases: false];
        }
        if has(sel!(_setPageVisibilityBasedProcessSuppressionEnabled:)) {
            let _: () = msg_send![&*prefs, _setPageVisibilityBasedProcessSuppressionEnabled: false];
        }
    }
}

/// wry's cookie calls wait for WebKit by running the main run loop for up to 1 s; on a timeout, one
/// more try.
fn twice<T>(f: impl Fn() -> wry::Result<T>) -> Result<T, String> {
    f().or_else(|_| f()).map_err(|e| e.to_string())
}

/// The cookies the browser would send to music.youtube.com, as name -> value (what WebView2's
/// GetCookies gives on Windows). wry's `cookies_for_url` compares domains exactly and so misses
/// the `.youtube.com` ones that carry the sign-in, so the domains are matched here. Coarser than a
/// browser: wry hands the domain over without its leading dot (a host-only `youtube.com` cookie looks
/// like a `.youtube.com` one) and paths are not checked. The sign-in cookies live on `.youtube.com`
/// only, so that does not change what the service sees.
fn music_cookies(wv: &WebView) -> Result<ytune_core::player::Cookies, String> {
    const HOST: &str = "music.youtube.com";
    let all = twice(|| wv.cookies())?;
    Ok(all
        .iter()
        .filter(|c| {
            c.domain().is_some_and(|d| {
                let d = d.trim_start_matches('.');
                HOST == d || HOST.ends_with(&format!(".{d}"))
            })
        })
        .map(|c| (c.name().to_string(), c.value().to_string()))
        .collect())
}

/// Signing out: every cookie of this player's store goes (the store is YTune's own; Windows does the
/// same with DeleteAllCookies), and `done` hears when WebKit has finished. Through WebKit itself:
/// wry's `delete_cookie` rebuilds the cookie without the leading dot of its domain, so WebKit looks
/// for a host-only cookie and the `.youtube.com` ones that carry the sign-in stay.
fn delete_all_cookies(wv: &WebView, done: std::sync::mpsc::Sender<Result<(), String>>) {
    use objc2_foundation::{NSDate, NSSet};
    use objc2_web_kit::WKWebsiteDataTypeCookies;
    use wry::WebViewExtMacOS;
    let wk = wv.webview();
    let answer = block2::RcBlock::new(move || {
        let _ = done.send(Ok(()));
    });
    // SAFETY: public WebKit API, called on the main thread with live objects. WebKit copies the block
    // for the asynchronous call (so `answer` may drop here) and calls it once, on the main thread; it
    // only sends on a channel. Should it never come, the caller's 5 s wait ends with an error.
    unsafe {
        let store = wk.configuration().websiteDataStore();
        let types = NSSet::from_slice(&[WKWebsiteDataTypeCookies]);
        store.removeDataOfTypes_modifiedSince_completionHandler(&types, &NSDate::distantPast(), &answer);
    }
}

/// `process-failed`, as the other backends send it; also in the service log, which shows no player
/// events otherwise.
fn process_failed(emit: &Emit, kind: &str) {
    ytune_core::log::log("player", json!({ "ev": "process-failed", "kind": kind }));
    emit(json!({ "ev": "process-failed", "p": { "kind": kind } }));
}

fn watch_url(id: &str) -> String {
    format!("https://music.youtube.com/watch?v={id}")
}

/// One hidden player: a borderless window kept off-screen (shown, like on Windows and Linux: a never
/// shown web view is the first one WebKit slows down) with the official web player in it.
struct Player {
    id: u64,
    /// counts the web views built, so an answer from an older one is recognised
    gen: u64,
    emit: Emit,
    /// the WebKit store of this data folder; None = a throwaway one (data folder under the temp folder)
    store: Option<[u8; 16]>,
    window: Window,
    wv: Option<WebView>,
    on_watch: bool,
    ad_layout: bool,
    /// when the page last sent `yt-time` while playing or buffering (the bridge sends one a second);
    /// None = not expected (no page yet, one still loading, or paused): a hang is only seen where
    /// the music stopped, so a rebuild (which plays) never undoes a pause. A new one for each view.
    beat: Rc<Cell<Option<Instant>>>,
    /// when the last hang was reported (see `HANG_AGAIN`)
    hung_at: Cell<Option<Instant>>,
    /// App Nap opt-out while this player lives: the host has no visible window, and a napping
    /// process would slow the bridge's messages and the service's own timers
    awake: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Player {
    fn new(id: u64, dir: PathBuf, emit: Emit, target: &EventLoopWindowTarget<HostMsg>) -> Result<Player, String> {
        let window = WindowBuilder::new()
            .with_title("YTune player")
            .with_decorations(false)
            .with_focused(false)
            .with_inner_size(LogicalSize::new(480.0, 360.0))
            .with_position(LogicalPosition::new(OFF_SCREEN, OFF_SCREEN))
            .build(target)
            .map_err(|e| e.to_string())?;
        let store = (!under_temp(&dir)).then(|| store_id(&dir));
        let awake = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &NSString::from_str("YTune plays music"),
        );
        let mut p = Player { id, gen: 0, emit, store, window, wv: None, on_watch: false, ad_layout: false, beat: Rc::default(), hung_at: Cell::new(None), awake };
        // about:blank until the first track: cookies can be read before anything plays
        p.build("about:blank");
        Ok(p)
    }

    fn build(&mut self, url: &str) {
        self.wv = None;
        let lean_js = format!("window.__YTL_LEAN_CSS = {};", serde_json::to_string(LEAN_CSS).unwrap());
        // a late callback of the old view cannot arm the new one's watchdog
        self.beat = Rc::default();
        self.gen += 1;
        let (emit, beat) = (self.emit.clone(), self.beat.clone());
        let (dead_emit, dead_beat) = (self.emit.clone(), self.beat.clone());
        let nav_beat = self.beat.clone();
        let mut b = WebViewBuilder::new()
            .with_url(url)
            .with_user_agent(&safari_ua())
            .with_autoplay(true)
            .with_background_throttling(BackgroundThrottlingPolicy::Disabled)
            .with_initialization_script(CONSENT_JS)
            .with_initialization_script(&lean_js)
            .with_initialization_script(BRIDGE_JS)
            .with_ipc_handler(move |req| {
                let v: serde_json::Value = serde_json::from_str(req.body()).unwrap_or_default();
                if v["ev"] == "yt-time" {
                    // 1 playing, 3 buffering
                    beat.set(matches!(v["p"]["s"].as_i64(), Some(1 | 3)).then(Instant::now));
                }
                emit(v);
            })
            // a navigation the page starts itself (a reload, the bridge's fallback): quiet until it reports
            .with_on_page_load_handler(move |ev, _| {
                if matches!(ev, wry::PageLoadEvent::Started) {
                    nav_beat.set(None);
                }
            })
            // the web process died (WebKit ended it, or it crashed): the service asks for a new view
            .with_on_web_content_process_terminate_handler(move || {
                dead_beat.set(None);
                process_failed(&dead_emit, "terminated");
            });
        b = match self.store {
            Some(id) => b.with_data_store_identifier(id),
            None => b.with_incognito(true),
        };
        if std::env::var("YTUNE_TEST_MUTE").is_ok_and(|v| v == "1") {
            b = b.with_initialization_script(TEST_MUTE_JS);
        }
        let built = b.build(&self.window);
        match built {
            Ok(wv) => {
                no_hidden_throttling(&wv);
                self.on_watch = url.contains("music.youtube.com/watch");
                self.wv = Some(wv);
                (self.emit)(json!({ "ev": "tui-ready", "p": { "url": url } }));
            }
            Err(e) => (self.emit)(json!({ "ev": "tui-error", "p": { "where": "webview", "e": e.to_string() } })),
        }
    }

    /// The hang watchdog (called at least once a second): a page that was sending `yt-time` and went
    /// quiet for `HANG` is reported once, as a failed process; the service then rebuilds the view.
    fn watch(&self) {
        if !self.beat.get().is_some_and(|t| t.elapsed() >= HANG) {
            return;
        }
        // another hang soon after a rebuild waits out the rest of the minute (stays armed: no loop of
        // rebuilds, but no hang left alone for good either)
        if self.hung_at.get().is_some_and(|t| t.elapsed() < HANG_AGAIN) {
            return;
        }
        self.beat.set(None);
        self.hung_at.set(Some(Instant::now()));
        process_failed(&self.emit, "unresponsive");
    }

    /// Clicks the skip button at the place the page gave (CSS pixels from the top left, the center of
    /// the button), as a real mouse click: the page only accepts trusted clicks. The events go
    /// straight to the web view, not through the window, so nothing gets activated or focused.
    fn click_skip(&self, gen: u64, at: &serde_json::Value) {
        let (Some(x), Some(y), Some(wv)) = (at["x"].as_f64(), at["y"].as_f64(), &self.wv) else {
            return self.skip_result(false, &serde_json::Value::Null);
        };
        if gen != self.gen {
            return self.skip_result(false, &serde_json::Value::Null);
        }
        use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
        use objc2_foundation::NSPoint;
        use wry::WebViewExtMacOS;
        let view = wv.webview();
        let win = wv.ns_window();
        // window coordinates start at the bottom left; the web view fills the window
        let p = NSPoint::new(x, view.frame().size.height - y);
        let now = NSProcessInfo::processInfo().systemUptime();
        let mut sent = 0;
        for (ty, down) in [(NSEventType::LeftMouseDown, true), (NSEventType::LeftMouseUp, false)] {
            let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                ty,
                p,
                NSEventModifierFlags::empty(),
                now,
                win.windowNumber(),
                None,
                0,
                1,
                if down { 1.0 } else { 0.0 },
            );
            if let Some(e) = e {
                if down {
                    view.mouseDown(&e);
                } else {
                    view.mouseUp(&e);
                }
                sent += 1;
            }
        }
        // found = clicked: both events went out
        self.skip_result(sent == 2, &at["onBtn"]);
    }

    /// `tui-skip` as on the other platforms; also in the service log, which shows no player events.
    fn skip_result(&self, found: bool, on_btn: &serde_json::Value) {
        ytune_core::log::log("player", json!({ "ev": "tui-skip", "found": found, "onBtn": on_btn }));
        (self.emit)(json!({ "ev": "tui-skip", "p": { "found": found, "onBtn": on_btn } }));
    }

    fn cookies(&self) {
        let Some(wv) = &self.wv else {
            return (self.emit)(json!({ "ev": "tui-cookies", "p": { "ok": false, "e": "player not ready" } }));
        };
        match music_cookies(wv) {
            Ok(c) => (self.emit)(json!({ "ev": "tui-cookies", "p": { "ok": true, "cookies": c } })),
            Err(e) => (self.emit)(json!({ "ev": "tui-cookies", "p": { "ok": false, "e": e } })),
        }
    }

    fn eval(&self, js: &str) {
        if let Some(w) = &self.wv {
            let _ = w.evaluate_script(js);
        }
    }

    fn place(&self) {
        // desktop size while an ad runs so YouTube lays out its skip button
        let (w, h) = if self.ad_layout { (1280.0, 720.0) } else { (480.0, 360.0) };
        self.window.set_inner_size(LogicalSize::new(w, h));
        self.window.set_outer_position(LogicalPosition::new(OFF_SCREEN, OFF_SCREEN));
    }

    /// Runs one command; false = this player is finished (dropped by the host).
    fn handle(&mut self, cmd: PCmd, _target: &EventLoopWindowTarget<HostMsg>) -> bool {
        match cmd {
            PCmd::Load(id) => {
                if self.on_watch {
                    self.eval(&bridge_cmd(&format!("{{op:'load',id:{}}}", serde_json::to_string(&id).unwrap())));
                } else if let Some(w) = &self.wv {
                    self.beat.set(None);
                    let _ = w.load_url(&watch_url(&id));
                    self.on_watch = true;
                }
            }
            PCmd::Cmd(c) => {
                // a pause the page may not see (it could hang right now): no hang report, whose
                // rebuild would play against it
                if c.contains("pauseVideo") {
                    self.beat.set(None);
                }
                if self.on_watch {
                    self.eval(&bridge_cmd(&c));
                }
            }
            PCmd::Eval(js) => self.eval(&js),
            PCmd::Reload(id) => {
                if let Some(w) = &self.wv {
                    self.beat.set(None);
                    let _ = w.load_url(&watch_url(&id));
                    self.on_watch = true;
                }
            }
            PCmd::SetAd(ad) => {
                if ad != self.ad_layout {
                    self.ad_layout = ad;
                    self.place();
                }
            }
            PCmd::Recreate(id) => {
                let url = if id.is_empty() { "about:blank".to_string() } else { watch_url(&id) };
                self.build(&url);
            }
            PCmd::Cookies => self.cookies(),
            PCmd::DeleteCookies(tx) => match &self.wv {
                Some(w) => delete_all_cookies(w, tx),
                None => {
                    let _ = tx.send(Err("player not ready".into()));
                }
            },
            PCmd::Shutdown => return false,
            // sign-in follows in its own item
            PCmd::SkipAd => {
                if let Some(w) = &self.wv {
                    // the answer comes on the main thread, but in a closure that must be Send: the host
                    // loop gets the place and clicks (see `click_skip`)
                    let (id, gen) = (self.id, self.gen);
                    let asked = w.evaluate_script_with_callback("window.__ytuneSkipRect ? window.__ytuneSkipRect() : null", move |r| {
                        post(HostMsg::SkipAt { id, gen, at: serde_json::from_str(&r).unwrap_or_default() });
                    });
                    if asked.is_err() {
                        self.skip_result(false, &serde_json::Value::Null);
                    }
                }
            }
            PCmd::Login | PCmd::CloseLogin | PCmd::LoginPage(_) => {}
        }
        true
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // the web view goes before the window it lives in
        self.wv = None;
        // SAFETY: `awake` is the token beginActivityWithOptions:reason: returned, ended once
        unsafe { NSProcessInfo::processInfo().endActivity(&self.awake) };
    }
}
