# YTune on macOS: port plan

Branch: `macos-port`. Upstream: NetoTTT/YTune (Windows + Linux only). Task list with status: [TODO.md](TODO.md).

## Goal

Milestone 1: the terminal app (`ytune-tui`) and its background service play YouTube Music on macOS 14 or newer (Apple Silicon first, Intel if free):
search, queue, play/pause/seek, sign-in, cover art, media keys.

Later (milestone 2, optional): the Slint desktop app (`ytune-lite`) and a `.app` bundle.

Non-goals: Mac App Store, notarized releases, Last.fm, changing upstream behavior on Windows/Linux.

## Baseline on macOS (measured 2026-12-11, upstream 0.2.1)

| Check | Result |
|---|---|
| `cargo check --locked -p ytune-tui` | OK (17 s). The TUI already compiles. |
| `cargo check --locked -p ytune-lite` | FAILS: `crates/ytune-platform/Cargo.toml` pulls `ksni` (D-Bus tray) for every non-Windows OS, so `libdbus-sys` needs `pkg-config` + D-Bus. |
| `cargo test --locked -p ytune-tui --bins` | 163 passed |
| `cargo test --locked -p ytune-service --lib` | 45 passed, 1 failed: `ipc::tests::round_trip_and_single_instance` (`"service closed the connection"`, 3/3 runs) |
| `cargo test --locked -p ytune-tui` (all targets) | does not compile: `apps/ytune-tui/examples/components.rs` uses `#[path = "../../src/ui/components.rs"]` inside `mod ui`, which resolves through the missing folder `examples/ui/` (POSIX path rules; Windows resolves it lexically) |
| Playback | impossible: `crates/ytune-service/src/player/mod.rs` returns `"the web player is not available on this platform yet (browse-only)"` for every OS but Windows/Linux |

So the work is the hidden player, not the build.

## Facts that shape the design

From the sources in use (wry 0.58.2, tao 0.38.0, souvlaki 0.8.3, discord-rich-presence 1.1.0):

- **tao on macOS:** the `EventLoop` must be created on the main thread (`"on macOS, EventLoop must be created on the main thread!"`). There is no `with_any_thread` for macOS. Creating a second loop after dropping the first is not supported. Use `run_return`. Hide the Dock icon with `EventLoopExtMacOS::set_activation_policy(ActivationPolicy::Accessory)` before running.
- **wry on macOS (WKWebView):** `build` needs the main thread (`Error::NotMainThread`).
  - Available: `cookies()`, `cookies_for_url()`, `delete_cookie()` (blocking; they pump the main run loop for up to 1 s), `with_autoplay(true)` (no user gesture needed), `with_background_throttling(BackgroundThrottlingPolicy::Disabled)` (macOS 14+), `with_ipc_handler`, `with_initialization_script`, `evaluate_script(_with_callback)`, `with_user_agent`.
  - `WebContext::new(Some(dir))` is **ignored** on macOS. Use `WebViewBuilderExtDarwin::with_data_store_identifier([u8; 16])` (macOS 14+) for a persistent, separate profile.
  - `WebViewBuilderExtDarwin::with_on_web_content_process_terminate_handler` reports a crashed web process.
- **souvlaki on macOS** uses MPNowPlayingInfoCenter / MPRemoteCommandCenter; `PlatformConfig.hwnd` is ignored, `use_zbus` has no effect. Remote commands need a running main run loop (the tao loop gives one).
- **Discord presence** works on macOS as is (unix socket under `$TMPDIR`).
- **Today's threading:**
  - The service's main thread runs the queue/server loop (`crates/ytune-service/src/server.rs` `run`).
  - The player is created lazily from that loop (`queue_session.rs` `ensure_player`), destroyed on hibernate (`policy.rs`), and recreated on wake or after a web-process crash (`PCmd::Recreate`).
  - The Windows backend runs its own tao loop on a spawned thread (`with_any_thread(true)`); Linux runs GTK on a spawned thread.
  - `--play-test` and `--standalone` create the player inside the TUI process, whose main thread runs the terminal.

## Design

**One main-thread host per process, for the whole process lifetime.** On macOS:

```
main thread                         worker thread "ytune-main-work"
-----------                         --------------------------------
tao EventLoop<HostMsg> (Accessory)  run_service() / play_test()  (unchanged code)
  owns: hidden player window+WebView     |
        login window+WebView             | player::start(dir, gpu_off, emit)
  handles HostMsg::{Create, Cmd(PCmd),   |   -> HostMsg::Create via EventLoopProxy, wait <= 30 s for ready
        Exit(code)}                      | PlayerHandle -> HostMsg::Cmd(PCmd)
  run_return -> exit code <--------------+ returns -> HostMsg::Exit(code)
```

- New file `crates/ytune-service/src/player/macos.rs`:
  - `pub fn host_main(f: impl FnOnce() -> i32 + Send + 'static) -> i32` builds the loop, stores the proxy in a `OnceLock`, runs `f` on a worker thread and returns its exit code.
  - `pub fn spawn(...)` is the backend that `player::start` calls.
  - Without a host (`host_main` not running), `start` returns the old "browse-only" error, so nothing that calls the player without a host can crash.
- Messages: `Create`, `Cmd(PCmd)` and `Exit`. Hibernate sends `Shutdown`, which drops that player's WebView and window, **never the loop**. `Recreate` rebuilds the WebView.
- The host never takes the focus from the terminal (`set_activate_ignoring_other_apps(false)`, Accessory policy: no Dock icon). Only the sign-in window asks for it.
- Call sites that need `host_main` on macOS: `Cli::Service` (`apps/ytune-tui/src/main.rs`) and `--play-test`. `--standalone` stays unsupported on macOS (its main thread is the terminal): print a message and use the service.
- WebView setup mirrors `win.rs`/`linux.rs`:
  - init scripts `window.__YTL_LEAN_CSS = …` then `BRIDGE_JS`, the IPC handler that emits each message, `about:blank` first, events `tui-ready` / `tui-error`;
  - plus `with_autoplay(true)` and `with_background_throttling(Disabled)`;
  - a WebKit store per data folder: a non-persistent one (`with_incognito`) when the folder is under the temp folder, so test runs leave nothing behind; otherwise `with_data_store_identifier` with a fixed hash of the folder (FNV-1a, stable across Rust versions, so the sign-in survives updates).
- Keep-alive for a window nobody sees:
  - App Nap opt-out (`NSProcessInfo beginActivityWithOptions`, held while a player exists);
  - throttling disabled: wry's policy covers only process suspension; WebKit still slows the timers of a page nobody sees to once a second (the bridge then reports every ~4 s, measured), so three private WebKit preferences turn that off (`_setHiddenPageDOMTimerThrottlingEnabled:`, `…AutoIncreases:`, `_setPageVisibilityBasedProcessSuppressionEnabled:`), each sent only if the object responds to it;
  - tried and dropped: an on-screen window at alpha 0 (events came, but playback did not advance).
- Platform code only in new files plus narrow `cfg(target_os = "macos")` edits, so rebasing on upstream stays cheap. Windows/Linux code paths must not change.

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| WebKit throttles or suspends the hidden page (timers, media) | track changes late, time stalls | throttling off (wry policy + private WebKit preferences) + App Nap opt-out; M08 watches `yt-time` for 200 s, M08b with the screen locked |
| Apple removes those private preferences | the bridge falls back to one event every ~4 s | each is sent only if the object responds to it, so nothing breaks; M08 shows it |
| Google refuses sign-in in an embedded WKWebView ("browser may not be secure") | no account features | Safari user agent on the login WebView only (M10) |
| Skip-ad needs a trusted click (Windows uses DevTools input, Linux synthetic GDK events) | skip button does nothing | synthetic `NSEvent` mouse down/up on the hidden window (M11) |
| WebKit publishes its own Now Playing and fights souvlaki | wrong media-key target | test; disable one side (M12) |
| The web process crashes or hangs | player stays dead | crash: wry's web-content-terminate handler; hang: watchdog on missing bridge events; both → `process-failed` → recreate (M13) |
| Upstream moves fast (several releases a week) | rebase conflicts | small diff surface, rebase often (M24) |
| Test runs touch the real profile (service, config, Discord, WebKit store, audio) | lost sign-in, noise, stopped music | every check runs through `macos-port/iso.sh`: temp data folder, socket and config, non-persistent WebKit store, Discord off, muted |

## Effort

Milestone 1 ≈ 1–2 weeks of developer time, mostly M05–M13 plus testing with sign-in and ads. Milestone 2 ≈ 2 more weeks.

## How the work runs

- One main thread (Opus) owns the design items marked `Worker: opus` and reviews everything.
- Items marked `Worker: haiku` go to Haiku subagents, in parallel when their files do not overlap. Only one cargo build runs at a time.
- Before an item's change is committed, a separate reviewer agent (Opus, fresh context, sees only the diff and the item) reviews it: correctness, no change to Windows/Linux behavior, nothing private or unsafe to publish. Its findings are fixed first.
- One commit per TODO item, message `macos: Mxx <title>`, so an evaluator can read each item's diff with `git log --grep "Mxx"`. Each commit is pushed to the fork's `macos-port` branch after a privacy check. Never to `main`, never tags: those trigger the release and pages workflows.
- An evaluator agent (Haiku) loops over TODO.md with the rules in its "Evaluator" section.
