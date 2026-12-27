#!/usr/bin/env bash
# Tries the current build on made-up tasks, with its own daemon: `mise run try` (docs/testing.md).
#
#   try.sh [--reset] [--prepare]   build, replace the test daemon, open the TUI
#                                  --reset: on fresh sample data; --prepare: without the TUI
#   try.sh COMMAND...              run a local tdo command, without building
#
# Everything is in target/try. tdo gets its own HOME, configuration, state and socket, so it never
# reaches your own tasks, daemon, login service or notifications.
set -euo pipefail

root=$(CDPATH= cd -- "$(dirname "$0")/.." >/dev/null && pwd -P)
data="$root/target/try"
config="$data/config/twydo/config.toml"

die() {
  echo "try.sh: $1" >&2
  exit 2
}

# Prints the socket's path and makes its directory. A Unix socket path is limited to 104 bytes on
# macOS and 108 on Linux, so a deep worktree gets a short one in /tmp. Somebody else may have made
# that directory: it must be a real one, ours and private.
socket_path() {
  python3 -I - "$root" "$data/run/tdo.sock" <<'PY'
import hashlib, os, stat, sys

root, path = sys.argv[1:]
if len(os.fsencode(path)) > 100:
    key = hashlib.sha256(os.fsencode(root)).hexdigest()[:12]
    path = f"/tmp/twydo-try-{os.getuid()}-{key}/tdo.sock"
directory = os.path.dirname(path)
os.makedirs(os.path.dirname(directory), exist_ok=True)
try:
    os.mkdir(directory, 0o700)
except FileExistsError:
    pass
info = os.lstat(directory)
if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
    sys.exit(f"try.sh: {directory} must be a directory of yours with mode 0700")
print(path)
PY
}

# Refuses a path outside the test data.
inside() {
  python3 -I -c 'import os, sys
root, path = map(os.path.realpath, sys.argv[1:])
sys.exit(not path.startswith(root + os.sep))' "$data" "$1" ||
    die "$1 would leave the test setup; use a folder in target/try"
}

# Waits until no daemon holds the test data. `daemon stop` returns once the socket is gone, which
# is before a daemon has finished its last write.
wait_unlocked() {
  python3 -I - "$data"/state/twydo/vdirs/*/daemon.lock <<'PY'
import fcntl, os, sys, time

deadline = time.monotonic() + 10
for path in filter(os.path.exists, sys.argv[1:]):
    with open(path) as lock:
        while True:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() > deadline:
                    sys.exit(f"try.sh: a daemon still holds {path}")
                time.sleep(0.05)
PY
}

# The configuration names its vdir by absolute path. tdo keeps list preferences in this file, so it
# is written once and only checked afterwards.
config_vdir() {
  python3 -I -c 'import json, sys; print("vdir =", json.dumps(sys.argv[1], ensure_ascii=False))' \
    "$data/vdir"
}

check_config() {
  [[ ! -e "$config" ]] || grep -qxF -- "$(config_vdir)" "$config" ||
    die "target/try belongs to another directory; run 'mise run try --reset'"
}

# Runs tdo from the test setup in place of this script.
exec_tdo() {
  export "${tdo_env[@]}"
  exec "$data/bin/tdo" "$@"
}

use_sandbox() {
  local socket
  socket=$(socket_path) || exit 2
  tdo_env=(
    HOME="$data/home"
    XDG_CONFIG_HOME="$data/config"
    XDG_STATE_HOME="$data/state"
    TWYDO_SOCKET="$socket"
    TWYDO_NOTIFIER=off
  )
}

reset=
prepare=
while [[ $# -gt 0 ]]; do
  case "$1" in
    --reset) reset=1 ;;
    --prepare) prepare=1 ;;
    *) break ;;
  esac
  shift
done

if [[ $# -gt 0 ]]; then
  [[ -z "$reset$prepare" ]] || die "--reset and --prepare take no command"
  case "$1" in
    backup | op | export-json | query | status | tags | tui) ;;
    daemon)
      case "$#:${2:-}" in
        2:ping | 2:status | 2:stop) ;;
        *) die "only 'daemon ping', 'daemon status' and 'daemon stop' run here" ;;
      esac
      ;;
    *) die "'$1' does not run here; use backup, op, export-json, query, status, tags, tui or daemon" ;;
  esac
  if [[ "$1" == backup ]]; then
    # These name folders, which only here are made-up tasks.
    folder=
    for arg in "$@"; do
      case "$folder:$arg" in
        1:*) inside "$arg" ;;
        :--from=* | :--out=*) inside "${arg#*=}" ;;
      esac
      [[ "$arg" == --from || "$arg" == --out ]] && folder=1 || folder=
    done
  fi
  for arg in "$@"; do
    case "$arg" in
      --vdir | --vdir=* | --socket | --socket=* | --config | --config=*)
        die "$arg would leave the test setup"
        ;;
    esac
  done
  [[ -x "$data/bin/tdo" && -e "$config" ]] || die "nothing built yet; run 'mise run try' first"
  check_config
  use_sandbox
  exec_tdo "$@"
fi

[[ -n "$reset" ]] || check_config
cd "$root"
build_dir=${CARGO_TARGET_DIR:-target}
# Named, so cargo's own settings cannot put the build elsewhere and leave a stale one here.
cargo build -p tdo --target-dir "$build_dir"
use_sandbox
mkdir -p "$data/bin" "$data/home"

# Replaced before the old daemon stops: a TUI still open from the previous build restarts a daemon
# from its own binary, which no longer exists.
cp "$build_dir/debug/tdo" "$data/bin/tdo.new"
mv -f "$data/bin/tdo.new" "$data/bin/tdo"
(exec_tdo daemon stop) ||
  die "cannot stop the test daemon; if this directory was moved, kill the old one: pgrep -f 'tdo daemon --socket'"
wait_unlocked

if [[ -n "$reset" || ! -d "$data/vdir" ]]; then
  rm -rf "$data/vdir.new" "$data/vdir.old"
  python3 tools/demo_vdir.py "$data/vdir.new"
  # The old data goes only now that the new sample is complete.
  rm -rf "$data/state" "$data/config"
  [[ ! -d "$data/vdir" ]] || mv "$data/vdir" "$data/vdir.old"
  mv "$data/vdir.new" "$data/vdir"
  rm -rf "$data/vdir.old"
fi
if [[ ! -e "$config" ]]; then
  mkdir -p "$(dirname "$config")"
  cat > "$config.new" <<TOML
$(config_vdir)

[storage]
format = "new"

[daemon]
unit_warning = false
TOML
  mv "$config.new" "$config"
fi

[[ -n "$prepare" ]] || exec_tdo
