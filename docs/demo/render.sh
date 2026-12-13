#!/usr/bin/env bash
# Re-renders the README demo from docs/demo/tui.tape against a generated demo vdir.
# Run from anywhere: `mise run demo`. Needs vhs, ttyd and ffmpeg (mise installs vhs and ttyd,
# except on macOS where ttyd has no release: `brew install ttyd`).
#
# The demo data is the synthetic sample vdir with its dates moved to today
# (tools/demo_vdir.py). Config and state live in a temporary directory, so the render never
# reads or writes your own Twydo config, vdir or journal.
set -euo pipefail
cd "$(dirname "$0")/../.."

command -v ffmpeg >/dev/null || { echo "render.sh: vhs needs ffmpeg on PATH" >&2; exit 1; }
cargo build --release --quiet
cargo build --release --quiet -p twydo-testdav --example serve

# The demo runs in New York time; generate its dates for today there too.
export TZ=America/New_York
demo_dir=$(mktemp -d)
# The demo daemon listens on its own socket, never your own daemon's; stop it before cleaning up.
export TWYDO_SOCKET="$demo_dir/tdo.sock"
# Its fixture is dated today, so reminders would be due: never raise real notifications.
export TWYDO_NOTIFIER=off
dav_pid=
cleanup() {
  [[ -n "$dav_pid" ]] && kill "$dav_pid" 2>/dev/null || true
  # The daemon answers only a client with its own configuration.
  XDG_CONFIG_HOME="$demo_dir/config" XDG_STATE_HOME="$demo_dir/state" \
    target/release/tdo daemon stop >/dev/null 2>&1 || true
  rm -rf "$demo_dir"
}
trap cleanup EXIT
python3 tools/demo_vdir.py "$demo_dir/vdir" --today "$(date +%F)"
mkdir -p "$demo_dir/config/twydo"
# A fake CalDAV server on localhost that holds the demo's lists: the daemon's startup list
# discovery asks it and finds nothing to adopt, so the demo never reaches for a real server.
target/release/examples/serve "$demo_dir/dav" $(cd "$demo_dir/vdir" && ls -d -- */ | tr -d /) \
  > "$demo_dir/dav.url" &
dav_pid=$!
for _ in $(seq 50); do [[ -s "$demo_dir/dav.url" ]] && break; sleep 0.1; done
[[ -s "$demo_dir/dav.url" ]] || { echo "render.sh: the fake CalDAV server did not start" >&2; exit 1; }
# A stand-in for vdirsyncer: there is no server, so a sync waits briefly and succeeds. The
# demo shows the TUI's sync states, not a real exchange.
cat > "$demo_dir/vdirsyncer" <<SH
#!/bin/sh
[ "\$1" = __probe ] && exit 0
sleep 1.5
# Report each list as synced, as vdirsyncer does, so the demo's edits count as sent.
[ "\$1" = sync ] && for d in "$demo_dir"/vdir/*/; do echo "Syncing twydo/\$(basename "\$d")" >&2; done
exit 0
SH
chmod +x "$demo_dir/vdirsyncer"
# Automatic sync is pushed far out, so only the tape's :sync shows a sync (the daemon's
# startup sync runs in the tape's hidden prologue).
cat > "$demo_dir/config/twydo/config.toml" <<TOML
vdir = "$demo_dir/vdir"
timezone = "America/New_York"

[storage]
format = "new"

[daemon]
unit_warning = false

[sync]
url = "$(cat "$demo_dir/dav.url")"
username = "alice"
password_command = ["echo", "secret"]
command = "$demo_dir/vdirsyncer"
metasync = false
batch_size = 1000
max_wait_secs = 3600
TOML

# The tape points XDG_CONFIG_HOME and XDG_STATE_HOME at the demo directory inside the recorded
# shell only: changing them here would also hide mise's own state from the vhs and ttyd shims.
export TWYDO_DEMO_DIR="$demo_dir" PATH="$PWD/target/release:$PATH"

if [[ "${1:-}" == "--shell" ]]; then
  # Debugging aid: a shell with the demo environment, to try the tape's keys by hand.
  XDG_CONFIG_HOME="$demo_dir/config" XDG_STATE_HOME="$demo_dir/state" VISUAL='nvim --clean' \
    "${SHELL:-bash}"
else
  vhs "${DEMO_TAPE:-docs/demo/tui.tape}"
fi
