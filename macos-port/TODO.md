# YTune macOS port: TODO

Plan and background: [PLAN.md](PLAN.md). Branch `macos-port`.

## Conventions

- **Status:** `todo` → `doing` → `done` (implementer) → `verified` or `reopened` (evaluator). `blocked` needs a note.
- **Worker:** `opus` = the main thread does it; `haiku` = may go to a Haiku subagent.
- **Needs-user:** `y` = acceptance needs a person (sign-in, listening, media keys, a real ad); the evaluator never picks those.
- **Review:** before an item is committed, a fresh Opus reviewer agent reviews its diff; findings are fixed first.
- **Commits:** one commit per item, message starts with `macos: Mxx `, pushed to `macos-port` (never `main`, never tags). Item diff: `git log --format=%H -E --grep "^macos: Mxx( |$)" | xargs -n1 git show --stat -p`.
- **Build first:** `cargo build --locked -p ytune-tui` (only one cargo build at a time).
- **Isolated runs:** every acceptance command that starts the app goes through `macos-port/iso.sh '<commands>'` as **one** shell call, with a 600 s timeout.
  - The script makes a throwaway data folder, IPC socket and TUI config under `$TMPDIR`. The player then uses a private, non-persistent WebKit store (from M07 on).
  - The service starts at volume 0, with Discord presence and media controls off.
  - On exit the script stops the isolated service and removes the folder.
  
  Inside the commands:
  - `"$B"` is the TUI binary and `"$LOG"` the isolated service log;
  - `yton` starts the isolated service;
  - `ytraw '<json>'` sends one raw request, e.g. `ytraw '{"id":1,"cmd":"player","args":{"op":"eval","js":"1"}}'`;
  - `ytplay VIDEO_ID` plays one track by id (no search involved).
  
  Never run `"$B" on|off|play…` outside the script: without its variables they reach the real service.
- **Test video id:** `dQw4w9WgXcQ` (any public 11-character id works).
- Acceptance commands that pipe use `set -o pipefail` (bash/zsh) or check the saved output, so a broken player cannot pass.

## Milestone 1: TUI + service

### M01 Test target compiles on POSIX
- Status: done
- Worker: haiku
- Files: apps/ytune-tui/examples/components.rs
- Change: the `#[path = "../../src/ui/…"]` attributes inside `mod ui { … }` resolve through the missing folder `examples/ui/`. Declare the modules at the top level of the example instead (paths relative to `examples/`, like the other examples). The example's behavior is unchanged.
- Acceptance: `cargo test --locked -p ytune-tui --no-run && cargo build --locked -p ytune-tui --examples` exits 0.
- Needs-user: n
- Evidence: implementer: `cargo test --locked -p ytune-tui --no-run` and `cargo build --locked -p ytune-tui --examples` exit 0 (2026-12-12).
- Verdict:

### M02 IPC round-trip test on macOS
- Status: done
- Worker: haiku (root cause), opus (fix)
- Files: crates/ytune-service/src/ipc.rs (test module only)
- Change: `ipc::tests::round_trip_and_single_instance` failed 3/3. Root cause: on unix the single-instance check in `Listener::bind` probes with `UnixStream::connect(ep)`, and that probe is queued in the backlog. It is accepted first, so the test's two-accept server never served `c2`. The product is fine: the probe reads EOF and ends. Linux has the same backlog behavior. Fix in the test only: the server accepts 3 connections on unix.
- Acceptance: `for i in 1 2 3; do cargo test --locked -p ytune-service --lib ipc:: || exit 1; done` passes.
- Needs-user: n
- Evidence: implementer: 3 runs of `cargo test --locked -p ytune-service --lib ipc::` passed; whole lib 46 passed, 1 ignored (2026-12-12).
- Verdict:

### M03 Process liveness without /proc
- Status: done
- Worker: haiku
- Files: crates/ytune-service/src/client.rs (`process_running`, used when waiting for an old service to exit)
- Change: the non-Windows branch checked `/proc/<pid>`, which is always false on macOS. Linux keeps `/proc`; other unix uses `libc::kill(pid, 0)` (alive on 0 or `EPERM`). Unit test: own pid → true, a reaped child → false.
- Acceptance: `cargo test --locked -p ytune-service --lib client::` passes, including `process_running_sees_self_and_exited_child`.
- Needs-user: n
- Evidence: implementer: `cargo test --locked -p ytune-service --lib client::` 7 passed, including `process_running_sees_self_and_exited_child` (2026-12-12).
- Verdict:

### M04 macOS dependencies for the service
- Status: done
- Worker: haiku
- Files: crates/ytune-service/Cargo.toml, Cargo.lock
- Change: `[target.'cfg(target_os = "macos")'.dependencies]`: tao 0.38, wry =0.58.2, objc2 0.6, objc2-foundation 0.3, objc2-app-kit 0.3 (the same objc2 line wry and tao use).
- Acceptance: `cargo check --locked -p ytune-tui` OK, and `git show <M04 commit> -- Cargo.lock` adds only dependency-list lines (no version changes, no new packages).
- Needs-user: n
- Evidence: implementer: `cargo check --locked -p ytune-tui` exit 0; Cargo.lock gained 3 dependency-list lines (2026-12-12).
- Verdict:

### M05 Main-thread host
- Status: done
- Worker: opus
- Files: crates/ytune-service/src/player/macos.rs (new), crates/ytune-service/src/player/mod.rs, crates/ytune-service/tests/macos_host.rs (new), crates/ytune-service/Cargo.toml (`[[test]] harness = false`)
- Change: `host_main(work)`:
  - builds `tao::EventLoop<HostMsg>` on the main thread with `ActivationPolicy::Accessory` (no Dock icon);
  - stores the proxy in a `OnceLock`;
  - runs `work` on the worker thread `ytune-main-work` and returns its exit code.
  
  Messages: `Create`, `Cmd(PCmd)` (`Shutdown` also removes the player) and `Exit`. The host never takes the focus (`set_activate_ignoring_other_apps(false)`). `player::start` asks the host for a player and waits up to 30 s. Without a host it returns the old "browse-only" error. In this item the host creates no player yet (M07).
- Acceptance: `cargo test --locked -p ytune-service --test macos_host` passes. That test file has no harness, so its `main` runs on the main thread: it checks that `host_main` returns the worker's code, and that `player::start` without a host fails with the browse-only error.
- Needs-user: n
- Evidence: implementer: `cargo test --locked -p ytune-service --test macos_host` printed `macos_host: ok` (2026-12-12).
- Verdict:

### M06 Service runs under the host
- Status: done
- Worker: opus
- Files: apps/ytune-tui/src/main.rs (`Cli::Service` arm only)
- Change: on macOS, `Cli::Service` runs `hosted(run_service)`, which calls `host_main`. The other OSes call `run_service` directly.
- Acceptance: `macos-port/iso.sh 'f="$(lsappinfo front)"; yton && sleep 3 && [ "$(lsappinfo front)" = "$f" ] && "$B" status --json >/dev/null && "$B" off && sleep 2 && ! pgrep -f "$LOG"'` exits 0. The service runs, never takes the focus from the front app, and stops. The service log path is unique to the run, so `pgrep` only matches the isolated service.
- Needs-user: n (a person can also confirm: no Dock icon appears)
- Evidence: implementer: the iso.sh check exited 0; front app unchanged, `status` answered, `off` left no process (2026-12-12).
- Verdict:

### M07 Hidden player backend
- Status: done
- Worker: opus
- Files: crates/ytune-service/src/player/macos.rs, apps/ytune-tui/src/main.rs (`--play-test` runs under the host)
- Change: a player is a borderless tao window kept off-screen, holding a wry WebView with:
  - `with_autoplay(true)` and `with_background_throttling(Disabled)`;
  - init scripts `window.__YTL_LEAN_CSS = …` + `BRIDGE_JS`;
  - an IPC handler that emits each message, `about:blank` first, then `tui-ready` / `tui-error`;
  - a WebKit store: `with_incognito(true)` when the data folder is under the temp folder (test runs leave nothing behind), else `with_data_store_identifier(id)` with `id` = a fixed hash of the data folder (FNV-1a, the same with every Rust version);
  - the user agent of this macOS's Safari (found while building it: WKWebView's own user agent names no browser and gets YouTube Music's "browser not supported" page, so `movie_player` never appears);
  - on consent.youtube.com, a click on the page's own "Reject all" form, at most twice per session (found while building it: in some regions a signed-out profile is sent there first, and nobody can click it in a hidden player).
  
  PCmds: `Load`, `Cmd`, `Eval`, `Reload`, `SetAd` (resize 1280×720 / 480×360), `Recreate` and `Shutdown` (drop the WebView, then the window; the loop stays). Same behavior as `win.rs`, which is the reference. With `YTUNE_TEST_MUTE=1` (set by iso.sh), every player the backend creates is muted (service and `--play-test`).
- Acceptance, both must pass:
  1. `macos-port/iso.sh 'set -o pipefail 2>/dev/null; "$B" --play-test dQw4w9WgXcQ 90 | tee "$XDG_DATA_HOME/pt.txt"; grep -q "PLAY-TEST OK" "$XDG_DATA_HOME/pt.txt"'` exits 0.
  2. `macos-port/iso.sh 'yton && ytplay dQw4w9WgXcQ && sleep 40 && "$B" status --json > "$XDG_DATA_HOME/s.json" && grep -q "\"playing\": true" "$XDG_DATA_HOME/s.json"'` exits 0: the service itself plays.
- Needs-user: n (a person can also confirm audio after unmuting)
- Evidence: implementer: acceptance 1 printed `PLAY-TEST OK: playback advanced (yt-time events: 22)`, exit 0; acceptance 2 exit 0 (`"playing": true`, `"muted": true`, `"volume": 0`) (2026-12-12). Events arrive every ~4 s while hidden: M08.
- Verdict:

### M08 No throttling while hidden
- Status: done
- Worker: opus
- Files: crates/ytune-service/src/player/macos.rs
- Change: hold an `NSProcessInfo` activity (App Nap opt-out, idle system sleep still allowed) while a player exists. Measured before the change: one `yt-time` every ~4 s, because WebKit slows the timers of a page nobody sees. Turn that off with WebKit's private preferences for hidden-page timer throttling, its growth and process suppression, each sent only where the object responds to it.
- Acceptance: `macos-port/iso.sh '"$B" --play-test dQw4w9WgXcQ 200 > "$XDG_DATA_HOME/pt.txt"; grep -q "PLAY-TEST OK" "$XDG_DATA_HOME/pt.txt" && awk "/yt-time/{s=\$0; sub(/^\\[ */,\"\",s); t=s+0; if(n++ && t-p>2.5){print \"GAP\",p,t; g=1} p=t} END{exit (g || n<100)}" "$XDG_DATA_HOME/pt.txt"'` exits 0. That means playback advanced, at least 100 `yt-time` events arrived, and no gap between them was over 2.5 s.
- Needs-user: n
- Evidence: implementer: acceptance exit 0, `PLAY-TEST OK: playback advanced (yt-time events: 160)`, no gap over 2.5 s (2026-12-12; reviewer's rerun: 157 events, largest gap 1.4 s). Before the change: one event every ~4 s.
- Verdict:

### M08b No throttling with the screen locked
- Status: todo
- Worker: opus
- Files: as M08
- Change: none expected; fix whatever this run shows.
- Acceptance: a person starts the M08 command, locks the screen for the whole 200 s, and the command exits 0.
- Needs-user: y
- Evidence:
- Verdict:

### M09 Cookies read and delete
- Status: done
- Worker: opus
- Files: crates/ytune-service/src/player/macos.rs, crates/ytune-service/Cargo.toml, Cargo.lock
- Change:
  - `PCmd::Cookies` reads `cookies()` and keeps those the browser would send to music.youtube.com (domain match done here: wry's `cookies_for_url` compares domains exactly and misses `.youtube.com`), then emits `tui-cookies {ok, cookies{name:value}}` (or `{ok:false,e}`). The wry call blocks for up to 1 s on the main thread; retry once on a timeout.
  - `PCmd::DeleteCookies` removes every cookie of the player's store through WebKit (`removeDataOfTypes:[cookies]`, as Windows' DeleteAllCookies) and answers on the channel from WebKit's completion. Found while building it: wry's `delete_cookie` drops the leading dot of the domain, so `.youtube.com` cookies (the sign-in) were never deleted.
  - New macOS dependencies `objc2-web-kit` and `block2`, same versions wry uses (Cargo.lock gains 2 dependency-list lines).
- Acceptance, both must pass:
  1. `macos-port/iso.sh '"$B" --play-test dQw4w9WgXcQ 30 > "$XDG_DATA_HOME/pt.txt"; grep -q "cookies ok=true" "$XDG_DATA_HOME/pt.txt"'` exits 0 (the count may be 0 in a fresh store).
  2. `macos-port/iso.sh 'yton && ytplay dQw4w9WgXcQ && sleep 15 && ytraw "{\"id\":10,\"cmd\":\"player\",\"args\":{\"op\":\"eval\",\"js\":\"document.cookie=\\\"SAPISID=m09probe;domain=.youtube.com;path=/;secure\\\"\"}}" && sleep 1 && ytraw "{\"id\":11,\"cmd\":\"player\",\"args\":{\"op\":\"cookies\"}}" && sleep 3 && ytraw "{\"id\":12,\"cmd\":\"get_cookies\"}" | grep -q m09probe && ytraw "{\"id\":13,\"cmd\":\"player\",\"args\":{\"op\":\"delete_cookies\"}}" | grep -q "\"ok\":true" && ytraw "{\"id\":14,\"cmd\":\"player\",\"args\":{\"op\":\"cookies\"}}" && sleep 3 && ytraw "{\"id\":15,\"cmd\":\"get_cookies\"}" > "$XDG_DATA_HOME/c.txt" && grep -q "\"ok\":true" "$XDG_DATA_HOME/c.txt" && ! grep -q m09probe "$XDG_DATA_HOME/c.txt"'` exits 0. It plants a `.youtube.com` probe cookie, sees it read, deletes, and sees it gone. The probe must be named `SAPISID` (or `__Secure-3PAPISID`): `get_cookies` returns cookies only when they look signed in, so with another name the check would pass without ever seeing the cookie.
- Needs-user: n
- Evidence: implementer: acceptance 1 exit 0 (`cookies ok=true`); acceptance 2 (probe cookie read, then gone after delete) exit 0 (2026-12-12). Before the WebKit delete, wry's delete_cookie left 6 of 6 cookies.
- Verdict:

### M10 Sign-in window
- Status: todo
- Worker: opus
- Files: crates/ytune-service/src/player/macos.rs
- Change: `PCmd::Login` opens a visible 520×720 window titled "YTune - sign in to YouTube Music" with a WebView on `LOGIN_URL`, on the same store as the player.
  - While the window is open, the app switches to the regular activation policy, gets a minimal Edit menu (so copy and paste work in the fields) and comes to the front. Afterwards it goes back to `Accessory`.
  - The page-load handler sends `LoginPage(url)`; closing the window sends `CloseLogin`.
  - Emits `tui-login {state: open|closed|error}`.
  - If Google refuses the embedded browser, set a Safari user agent on this WebView only.
- Acceptance: on the real profile, a person signs in from the TUI (settings, sign in). The window closes by itself and the TUI shows the account. After `ytune-tui off` and `ytune-tui on`, the account is still signed in.
- Needs-user: y
- Evidence:
- Verdict:

### M11 Skip-ad click
- Status: doing
- Worker: opus
- Files: crates/ytune-service/src/player/macos.rs, crates/ytune-service/Cargo.toml (NSGeometry feature), macos-port/checks/skip-click.sh
- Change: `PCmd::SkipAd` calls `evaluate_script_with_callback("window.__ytuneSkipRect ? window.__ytuneSkipRect() : null")`; the answer goes back to the host loop (`HostMsg::SkipAt`), which synthesizes `NSEvent` left mouse down/up at the rect center and hands them straight to the web view (`mouseDown:`/`mouseUp:`, not the window, so nothing is activated or focused), then emits `tui-skip {found, onBtn}`. Same contract as `win.rs` `skip_ad`.
- Pre-check, no person needed: `macos-port/iso.sh '. macos-port/checks/skip-click.sh'` exits 0 (a planted button with the skip class that only a trusted click removes).
- Acceptance: signed out, play tracks until a skippable ad appears (with the consent rejected, ads were rare in testing). Skip in the TUI skips it, and the service log shows `tui-skip` with `found:true` (the backend logs it with `ytune_core::log::log`, since the service logs no player events).
- Needs-user: y
- Evidence: implementer: code in; pre-check exit 0 (planted button removed only by a trusted click: found:true,onBtn:true, then found:false); reviewer also saw the full trusted event sequence at the exact pixel in the 1280×720 ad layout, front app unchanged. Real ad not seen yet (none in ~8 signed-out runs): the acceptance still needs a person (2026-12-12).
- Verdict:

### M12 Media keys and Now Playing
- Status: doing
- Worker: opus
- Files: crates/ytune-media/src/mpris.rs, crates/ytune-media/src/lib.rs (docs), crates/ytune-media/Cargo.toml (objc2 on macOS), Cargo.lock (one dependency-list line); crates/ytune-service/src/player/macos.rs if WebKit's own Now Playing has to be turned off
- Change:
  - Confirm that souvlaki (its macOS backend, reached through the `not(windows)` path) shows the track in Control Center and gets play/pause/next/prev from the media keys while the host loop runs.
  - souvlaki calls MPNowPlayingInfoCenter on the caller's thread (the service worker) with no autorelease pool. Wrap the updates in `objc2::rc::autoreleasepool` (or route them through the host) so a long-running service does not leak.
  - If WebKit's own Now Playing takes over, turn one side off.
  - Done so far, macOS only: souvlaki's `start`, `update`, `clear` and its drop run inside an autorelease pool (its cover download runs on a GCD queue: GCD's pools, drain timing not guaranteed). souvlaki also leaks the strings and the cover image of every metadata send (+1 retained, no pool helps), so the metadata is sent only when the track changes; a pause or seek sends only the state. Turning media off clears Control Center first. Whether Control Center shows YTune or WebKit's page, and the keys, need a person.
- Acceptance: a person presses the keyboard play/pause, next and previous keys and uses Control Center. The TUI follows, and Control Center shows the right title and cover.
- Needs-user: y
- Evidence: implementer: isolated runs with media controls on (≤20 s each): media on → pause → play → media off, still playing, no errors; reviewer's run with OBJC_DEBUG_MISSING_POOLS=YES: 0 missing-pool autoreleases on the media thread; Linux branch type-checks (armv7 musl target). Control Center and the keys still need a person (2026-12-12).
- Verdict:

### M13 Recover from a dead or hung web process
- Status: done
- Worker: opus
- Files: crates/ytune-service/src/player/macos.rs
- Change:
  - A crash: `WebViewBuilderExtDarwin::with_on_web_content_process_terminate_handler` emits `process-failed {kind:"terminated"}`. The queue then sends `Recreate` (existing logic in `queue_session.rs`).
  - A hang: a watchdog emits `process-failed {kind:"unresponsive"}` when the page was playing or buffering and no `yt-time` has arrived for 10 s. Paused pages are never reported (a rebuild plays, so it would undo the pause); navigations reset it; at most one report a minute (no rebuild loop if the page ever reports slower).
  - Both are also written to the service log with `ytune_core::log::log("player", …)`, since the service logs no player events.
- Acceptance: `macos-port/iso.sh 'yton && ytplay dQw4w9WgXcQ && sleep 30 && ytraw "{\"id\":9,\"cmd\":\"player\",\"args\":{\"op\":\"eval\",\"js\":\"setTimeout(()=>{const e=Date.now()+20000;while(Date.now()<e){}},0)\"}}" && sleep 35 && grep -q process-failed "$LOG" && "$B" status --json | grep -q "\"playing\": true"'` exits 0. The page hangs for 20 s at most, so nothing is left spinning. Never kill WebKit processes: they belong to every app on the machine.
- Needs-user: n
- Evidence: implementer: acceptance exit 0, one `process-failed` (unresponsive) in the log, playing again; paused page + 20 s hang: no report, still paused (2026-12-12).
- Verdict:

### M14 Standalone mode on macOS
- Status: done
- Worker: haiku
- Files: apps/ytune-tui/src/main.rs
- Change: `--standalone` cannot host the player on macOS, because the main thread is the terminal. At the top of `main`, on macOS, print `--standalone is not available on macOS; using the background service` to stderr when the flag is given, and ignore the flag.
- Acceptance: `macos-port/iso.sh '"$B" --standalone status --json 2>&1 | grep -q "not available on macOS"'` exits 0.
- Needs-user: n
- Evidence: implementer (Haiku): acceptance exit 0; `--standalone status --json` prints the macOS note on stderr and answers (2026-12-12).
- Verdict:

### M16 Update command on macOS
- Status: done
- Worker: haiku
- Files: apps/ytune-tui/src/self_update.rs, the TUI update button/footer code
- Change: upstream publishes no macOS asset, so `fetch_binary` would download a Linux tarball. On macOS: `ytune-tui update` prints `Updates are not published for macOS. Update from source: git pull && cargo install --locked --path apps/ytune-tui` before any download. Hide the Install button (the update check may still show the new version).
- Acceptance: `macos-port/iso.sh 'cp "$B" "$XDG_DATA_HOME/yt" && TMPDIR="$XDG_DATA_HOME" YTUNE_UPDATE_FROM=0.0.1 "$XDG_DATA_HOME/yt" update > "$XDG_DATA_HOME/u.txt" 2>&1; grep -q "not published for macOS" "$XDG_DATA_HOME/u.txt" && cmp -s "$B" "$XDG_DATA_HOME/yt" && ! ls -d "$XDG_DATA_HOME"/ytune-tui-update-* 2>/dev/null'` exits 0. The copy runs with its temp folder inside the run's folder, so a wrong build replaces only the copy and downloads nothing into the real temp folder.
- Needs-user: n
- Evidence: implementer (Haiku): acceptance exit 0; `update --check` reports the new version plus the source hint; `:update` only shows a notice; `cargo test --locked -p ytune-tui --bins` 163 passed (2026-12-12).
- Verdict:

### M17 Icon font on macOS
- Status: done
- Worker: haiku
- Files: apps/ytune-tui/src/icons_install.rs
- Change: on macOS, install to `~/Library/Fonts`, with the path built from `$HOME` (the `dirs` crate), skip `fc-cache`, and check by file instead of `fc-list`. Windows Terminal and Konsole steps are skipped.
- Acceptance: `macos-port/iso.sh 'H="$XDG_DATA_HOME/home"; mkdir -p "$H"; HOME="$H" "$B" --install-icons && ls "$H"/Library/Fonts/* && HOME="$H" "$B" --check-icons 2>&1 | grep -q "^\[ok\]  font file" && HOME="$H" "$B" --uninstall-icons && ! ls "$H"/Library/Fonts/* 2>/dev/null'` exits 0. `HOME` is set per command only, never exported, and the check reads the output line (`--check-icons` may exit 1 without a terminal).
- Needs-user: n
- Evidence: implementer (Haiku): acceptance exit 0 with HOME in the isolated folder: installed to Library/Fonts, `[ok]  font file`, removed (2026-12-12).
- Verdict:

### M18 --install message on macOS
- Status: done
- Worker: haiku
- Files: apps/ytune-tui/src/cmd_install.rs
- Change: the non-Windows text says to use the .deb. On macOS, say to use `cargo install --locked --path apps/ytune-tui` and link `ytune` / `yt` to it.
- Acceptance: `macos-port/iso.sh '"$B" --install 2>&1 | grep -q "cargo install"'` exits 0, and `git status --short` shows no new files.
- Needs-user: n
- Evidence: implementer (Haiku): acceptance exit 0; `--uninstall` prints the removal steps (2026-12-12).
- Verdict:

### M19 Build and run guide
- Status: done
- Worker: haiku
- Files: macos-port/BUILD.md (new), README.md (one line linking it)
- Change: prerequisites (Xcode command line tools, rustup stable, macOS 14 or newer), build, install, the `ytune` / `yt` aliases, first run, sign-in, where the data lives, and known limits (no desktop app yet, no self-update).
- Acceptance: with the prerequisites already installed (the evaluator never installs toolchains), this exits 0:
  `T="$(mktemp -d)"; (git clone -q -b macos-port "$PWD" "$T/c" && cd "$T/c" && cargo build --locked -p ytune-tui && macos-port/iso.sh '"$B" --play-test dQw4w9WgXcQ 90 > "$XDG_DATA_HOME/pt.txt"; grep -q "PLAY-TEST OK" "$XDG_DATA_HOME/pt.txt"'); rc=$?; rm -rf "$T"; exit $rc`
  It builds a second target folder in temp (about 3 GB of free disk, removed afterwards).
- Needs-user: n
- Evidence: implementer: acceptance exit 0: fresh clone of the pushed branch, `cargo build --locked -p ytune-tui` (no shared target or cache, 42 s), isolated 90 s play-test `PLAY-TEST OK`; clone removed (2026-12-12).
- Verdict:

## Milestone 2: desktop app and packaging (later)

### M15 Start at login
- Status: todo
- Worker: haiku (investigate first)
- Files: apps/ytune-tui/src/service/cli.rs, apps/ytune-tui/src/app/settings.rs
- Change: today `on --at-login` only silences output, and the TUI registers no autostart ("em breve" in settings). Add an explicit `autostart on|off` that writes or removes `~/Library/LaunchAgents/io.github.netottt.ytune-tui.plist` (running `<exe> service`) on macOS, with the path built from `$HOME` (the `dirs` crate).
- Acceptance: `macos-port/iso.sh 'H="$XDG_DATA_HOME/home"; mkdir -p "$H"; HOME="$H" "$B" autostart on && plutil -lint "$H"/Library/LaunchAgents/*.plist && HOME="$H" "$B" autostart off && ! ls "$H"/Library/LaunchAgents/*.plist 2>/dev/null'` exits 0. Never run `launchctl`, and never write the real `~/Library/LaunchAgents` during evaluation.
- Needs-user: n
- Evidence:
- Verdict:

### M20 Platform crate builds on macOS
- Status: todo
- Worker: haiku
- Files: crates/ytune-platform/Cargo.toml, crates/ytune-platform/src/lib.rs, crates/ytune-platform/src/macos/ (new)
- Change: gate `x11rb` / `ksni` to `target_os = "linux"`. Add a `macos/` module with the same API: `tray` (tray-icon), `hotkeys` (no-op first), and `chrome` / `fx` (no-op). Select it with `cfg(target_os = "macos")`.
- Acceptance: `cargo check --locked -p ytune-platform` OK without pkg-config or D-Bus installed.
- Needs-user: n
- Evidence:
- Verdict:

### M21 Desktop app compiles
- Status: todo
- Worker: opus
- Files: apps/ytune/Cargo.toml, apps/ytune/src/os/macos.rs (new), apps/ytune/src/os/mod.rs, apps/ytune/src/player/mod.rs
- Change:
  - Move `ytune-media` to `[dependencies]` and add a macOS target section.
  - In `os/macos.rs`: open URLs with `open`, autostart via a LaunchAgent, clipboard, and idle/pointer as stubs.
  - On macOS the desktop app always uses the service's player (`ytune-service` `remote.rs` client mode), with no in-process player.
- Acceptance: `cargo check --locked -p ytune-lite` OK.
- Needs-user: n
- Evidence:
- Verdict:

### M22 Desktop app runs and plays
- Status: todo
- Worker: opus
- Files: as M21, plus apps/ytune/tests/service_link.rs
- Change:
  - Fix what running shows, and disable the desktop updater on macOS (no signed macOS builds).
  - In `service_link.rs` `restart_hands_the_playback_over`, reap the stopped service (`b.wait()` on a thread) before `ensure_service`. Otherwise its zombie still answers `kill(pid, 0)` and the 15 s wait runs out. Linux has the same problem with `/proc`.
- Acceptance: `cargo test --locked -p ytune-lite --test service_link` passes. Then a person opens `ytune-lite`, searches, plays, uses the queue, and checks the tray icon.
- Needs-user: y
- Evidence:
- Verdict:

### M23 .app bundle and CI
- Status: todo
- Worker: haiku
- Files: apps/ytune/Packager-macos.toml (new), .github/workflows/ (new macOS job, build only)
- Change: an `.app` bundle with an ad-hoc signature (`codesign -s -`). A macOS CI job that builds and runs the unit tests and publishes nothing.
- Acceptance: `cargo packager --release -c apps/ytune/Packager-macos.toml` makes an `.app` that opens. The CI job passes on the fork (needs the owner's OK to push).
- Needs-user: y (push)
- Evidence:
- Verdict:

## Upkeep

### M24 Rebase on upstream
- Status: todo
- Worker: opus
- Files: all
- Change: `git fetch upstream && git rebase upstream/main`. Resolve conflicts and re-run the M01–M09 acceptance. The branch is public, so publishing the rebase needs `git push --force-with-lease origin macos-port`, only with the owner's OK.
- Acceptance: the branch is on top of the latest upstream, and the non-user acceptance commands pass.
- Needs-user: y (force-push)
- Evidence:
- Verdict:

### M25 `play <query>` finds nothing
- Status: done
- Worker: haiku (investigate first, report before changing code)
- Files: crates/ytune-core/src/innertube/ (search parsing), crates/ytune-service/src/queue_session.rs (`play_query`)
- Change: check after M07. Seen on 2026-12-12: `ytune-tui play never gonna give you up` gave an empty queue, but that run used the fake player, which makes the service offline (`serve_as` sets `offline` with `fake`), so it may not be a bug. Re-check on a real isolated service; if the queue stays empty, find out whether it is the search filter, the parser, or region/language, and whether Linux behaves the same (then it belongs upstream).
- Acceptance: `macos-port/iso.sh 'yton && "$B" play never gonna give you up && sleep 20 && "$B" queue --json | grep -q "\"videoId\""'` exits 0, or the item explains why it is upstream's.
- Needs-user: n
- Evidence: implementer: on a real isolated service (after M07) the acceptance exits 0: the search queued "Never Gonna Give You Up" (Rick Astley). Not a bug: the earlier run used the fake player, which makes the service offline. No code change (2026-12-12).
- Verdict:

### M26 Recovery restarts the track from 0:00
- Status: todo
- Worker: opus
- Files: crates/ytune-service/src/queue_session.rs (shared by every backend: belongs upstream)
- Change: after `process-failed` the service sends `Recreate(self.want)` with no position, so the track starts again from 0:00 (seen on macOS during M13's review; the code is the same on Windows/Linux). Rebuild on the same position, as `reload_want` does with `&t=`, and in the same play/pause state (a crash of a paused page now autoplays). Offer it upstream rather than keep it in the port.
- Acceptance: the M13 command, plus `"$B" status --json` after recovery shows the position within ~10 s of where the hang began (not near 0).
- Needs-user: n
- Evidence:
- Verdict:

## Evaluator

Rules for the evaluator agent (model: Haiku). Run it once per loop tick.

1. Pick the first item with `Status: done` and `Needs-user: n`. If none, report "nothing to evaluate" and stop.
2. Read its diff with the command under Conventions → Commits. Check that it touches only the listed files, or says why the extra files are needed. Windows/Linux code paths must not change, except where the item says so.
3. Build first, then run its acceptance command exactly, with a 600 s timeout. Commands that start the app always go through `macos-port/iso.sh`, as one shell call. If a run is killed, stop its service with `YTUNE_IPC=<folder>/y.sock target/debug/ytune-tui off`, using the `iso: <folder>` line the script printed.
4. Set `Status: verified` with `Evidence:` (the command, its exit code, the decisive output line), or `Status: reopened` with `Verdict:` (what failed, the shortest error line).
5. Never use the real profile, the real font folder, `launchctl` or toolchain installers.
6. Never kill a process you did not start, and never by name. Isolated services stop through `iso.sh`.
7. Never edit code, never commit, never push. The only file you edit is this TODO.md, and only the Status, Evidence and Verdict lines of the item you evaluated.
8. One item per tick. Only one cargo build at a time.
