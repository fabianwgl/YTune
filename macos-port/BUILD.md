# Build and run YTune on macOS (terminal app)

This guide covers the terminal app `ytune-tui` and its background service on macOS. The port is in progress. The desktop app is not available on macOS yet.

## What you need

- macOS 14 or newer.
- Xcode Command Line Tools: `xcode-select --install`
- Rust (stable) from [rustup.rs](https://rustup.rs). No Homebrew packages are needed.

## Get the code

Clone this repository and switch to the `macos-port` branch:

```bash
git clone <repository URL>
cd YTune
git switch macos-port
```

## Build

```bash
cargo build --release --locked -p ytune-tui
```

## Install

```bash
cargo install --locked --path apps/ytune-tui
ln -sf ~/.cargo/bin/ytune-tui ~/.cargo/bin/ytune
ln -sf ~/.cargo/bin/ytune-tui ~/.cargo/bin/yt
```

The binary goes to `~/.cargo/bin/ytune-tui`. The two links give you the short commands `ytune` and `yt`.

`ytune-tui --install` prints these steps again. `ytune-tui --uninstall` prints the removal steps. Stop the service first:

```bash
ytune off
rm -f ~/.cargo/bin/ytune ~/.cargo/bin/yt
cargo uninstall ytune-tui
```

This leaves your data in place (see "Where the data lives"). To remove the icon font too, run `ytune-tui --uninstall-icons` before `cargo uninstall`.

## First run

```bash
ytune
```

This opens the terminal app and starts the background service. The service plays music in a hidden YouTube Music web player (WebKit). Its window sits off-screen, with no Dock icon and no menu bar. It never takes keyboard focus from your terminal.

Closing the terminal app leaves the service (and the music) running. `ytune off` stops it.

Control the service from any terminal:

```bash
ytune on                    # start the service
ytune off                   # stop it
ytune status                # show its state
ytune play <search words>   # play the first match, then a radio of similar songs
```

Signed out, YouTube Music plays with ads. The first time, YouTube may show its cookie consent page. The hidden player answers it with "Reject all".

## Quick check (plays sound)

Warning: this plays a test track out loud for 60 seconds.

```bash
ytune-tui --play-test dQw4w9WgXcQ 60
```

A working setup prints `PLAY-TEST OK`.

## Icons (optional)

```bash
ytune-tui --install-icons     # copy the icon font to ~/Library/Fonts
ytune-tui --check-icons       # check it is there
ytune-tui --uninstall-icons   # remove it
```

Restart the terminal once after installing the icons.

## Where the data lives

- Service data and `service.log`: `~/.local/share/io.github.netottt.ytune-lite` (or `$XDG_DATA_HOME/io.github.netottt.ytune-lite` when `XDG_DATA_HOME` is set).
- Terminal app settings: `~/Library/Application Support/ytune/tui.toml`.
- Player cookies: a WebKit website-data store of its own, separate from Safari.

## Updating

Self-update is not available on macOS. `ytune update` says so. Update by hand:

```bash
cd YTune
git pull
cargo install --locked --path apps/ytune-tui
ytune off --save
ytune on
```

The music keeps playing during the build. Then restart the service so it runs the new binary; `--save` lets it go on where it stopped.

## Known limits on macOS

- Signing in to YouTube Music is not available yet.
- The skip-ad button does not work yet.
- Media keys and Now Playing do not work yet.
- The desktop app (`ytune-lite`) does not run yet.
- `--standalone` falls back to the service and prints a note.
- No self-update (see above).
- The service does not start at login yet.

## For developers

Run checks in a throwaway profile, so your real data is untouched:

```bash
macos-port/iso.sh '<commands>'
```

Task list: [TODO.md](TODO.md). Design: [PLAN.md](PLAN.md).
