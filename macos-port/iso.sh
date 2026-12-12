#!/bin/sh
# Isolated run for the acceptance checks in TODO.md: a throwaway data folder, IPC socket and TUI
# config under $TMPDIR (the player then uses a private, non-persistent WebKit store), the service
# starting at volume 0 with Discord presence and media controls off, and on exit the isolated service
# stopped and the folder removed (KEEP=1 keeps it). The real profile is never touched.
#
# Usage, from the repo root after `cargo build --locked -p ytune-tui`:
#   macos-port/iso.sh 'commands'
# Inside the commands: "$B" is the TUI binary, "$LOG" the service log, `yton` starts the isolated
# service, `ytraw '<json>'` sends one raw request to it, `ytplay VIDEO_ID` plays one track by id (no
# search involved). Run long checks with a 600 s timeout: a killed run skips the cleanup (then stop
# the service with YTUNE_IPC=<folder>/y.sock and `ytune-tui off`, the folder is printed first).
set -eu
[ $# -eq 1 ] || { echo "usage: macos-port/iso.sh 'commands'" >&2; exit 2; }
root="$(cd "$(dirname "$0")/.." && pwd)"
B="$root/target/debug/ytune-tui"
[ -x "$B" ] || { echo "iso.sh: build first: cargo build --locked -p ytune-tui" >&2; exit 2; }
tmp="${TMPDIR:-/tmp}"
tmp="${tmp%/}"
XDG_DATA_HOME="$(mktemp -d "$tmp/ytune-iso.XXXXXX")"
case "$XDG_DATA_HOME" in
"$tmp"/ytune-iso.*) ;;
*) echo "iso.sh: unexpected data folder: $XDG_DATA_HOME" >&2; exit 2 ;;
esac
YTUNE_IPC="$XDG_DATA_HOME/y.sock"
YTUNE_TUI_CONFIG="$XDG_DATA_HOME/tui.toml"
YTUNE_TEST_MUTE=1
LOG="$XDG_DATA_HOME/io.github.netottt.ytune-lite/service.log"
export B LOG XDG_DATA_HOME YTUNE_IPC YTUNE_TUI_CONFIG YTUNE_TEST_MUTE

# the service reads these at start: silent and invisible to the real session from the first moment
svc="$XDG_DATA_HOME/io.github.netottt.ytune-lite"
mkdir -p "$svc"
printf '%s\n' '{"volume":0}' >"$svc/service_state.json"
printf '%s\n' '{"discord":false,"media_controls":false}' >"$svc/service.json"

bin="$XDG_DATA_HOME/bin"
mkdir -p "$bin"
cat >"$bin/ytraw" <<'EOF'
#!/bin/sh
printf '%s\n' "$1" | nc -U -w 5 "$YTUNE_IPC"
EOF
cat >"$bin/yton" <<'EOF'
#!/bin/sh
exec "$B" on
EOF
cat >"$bin/ytplay" <<'EOF'
#!/bin/sh
ytraw "{\"id\":3,\"cmd\":\"play_tracks\",\"args\":{\"tracks\":[{\"videoId\":\"$1\",\"title\":\"test\"}],\"i\":0}}" >/dev/null
EOF
chmod +x "$bin/ytraw" "$bin/yton" "$bin/ytplay"
PATH="$bin:$PATH"
export PATH

stop() {
    "$B" off >/dev/null 2>&1 || true
    [ "${KEEP:-0}" = 1 ] || rm -rf "$XDG_DATA_HOME"
}
trap stop EXIT INT TERM
echo "iso: $XDG_DATA_HOME" >&2
sh -c "$1"
