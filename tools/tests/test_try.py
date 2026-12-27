import fcntl
import json
import os
import shutil
import stat
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SAMPLE = "crates/tdo/tests/data/standard-vdir"
TDO_ENV = ["HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "TWYDO_SOCKET", "TWYDO_NOTIFIER"]

# Stands in for cargo: each build writes a numbered stand-in for tdo.
CARGO = """#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
log = Path(os.environ["CALLS"])
build = 1 + sum(json.loads(l)["cmd"] == "cargo" for l in log.read_text().splitlines())
env = {k: os.environ.get(k) for k in %(env)r}
with log.open("a") as f:
    print(json.dumps({"cmd": "cargo", "args": sys.argv[1:], "env": env}), file=f)
if os.environ.get("FAIL_BUILD"):
    sys.exit(1)
out = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug" / "tdo"
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(Path(os.environ["FAKE_TDO"]).read_text().replace("BUILD = 0", f"BUILD = {build}"))
out.chmod(0o755)
""" % {"env": TDO_ENV}

TDO = """#!/usr/bin/env python3
import json, os, sys
BUILD = 0
env = {k: os.environ.get(k) for k in %(env)r}
with open(os.environ["CALLS"], "a") as f:
    print(json.dumps({"cmd": "tdo", "args": sys.argv[1:], "env": env, "build": BUILD,
                      "path": sys.argv[0]}), file=f)
if sys.argv[1:] == ["daemon", "stop"] and os.environ.get("FAIL_STOP"):
    sys.exit(1)
sys.exit(int(os.environ.get("TDO_EXIT", 0)) if sys.argv[1:2] == ["op"] else 0)
""" % {"env": TDO_ENV}


def tree(path):
    return {p.relative_to(path): p.read_bytes() for p in path.rglob("*") if p.is_file()}


class TryTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name).resolve()
        fakes = self.tmp / "fakes"
        fakes.mkdir()
        (fakes / "cargo").write_text(CARGO)
        (fakes / "cargo").chmod(0o755)
        (self.tmp / "tdo.py").write_text(TDO)
        self.log = self.tmp / "calls"
        self.log.write_text("")
        # From scratch, so nothing here can reach the developer's own setup or build.
        self.env = {
            "PATH": f"{fakes}:{os.environ['PATH']}",
            "CALLS": str(self.log),
            "FAKE_TDO": str(self.tmp / "tdo.py"),
            "HOME": str(self.tmp / "own-home"),
            "XDG_CONFIG_HOME": str(self.tmp / "own-config"),
            "XDG_STATE_HOME": str(self.tmp / "own-state"),
            "TWYDO_SOCKET": str(self.tmp / "own.sock"),
        }
        self.use_root(self.tmp / "a repo")

    def use_root(self, root):
        self.root = root
        self.data = root / "target/try"
        (root / "tools").mkdir(parents=True)
        for name in ("try.sh", "demo_vdir.py"):
            shutil.copy(REPO / "tools" / name, root / "tools" / name)
        shutil.copytree(REPO / SAMPLE, root / SAMPLE)

    def run_try(self, *args, code=0, cwd=None, **env):
        p = subprocess.run(
            [self.root / "tools/try.sh", *args],
            cwd=cwd or self.root,
            env={**self.env, **env},
            capture_output=True,
            text=True,
            timeout=60,
        )
        if code is None:
            self.assertNotEqual(p.returncode, 0, p.stderr)
        else:
            self.assertEqual(p.returncode, code, p.stderr)
        return p

    def entries(self):
        return [json.loads(l) for l in self.log.read_text().splitlines()]

    def calls(self):
        return [
            "cargo" if e["cmd"] == "cargo" else " ".join(["tdo", *e["args"]])
            for e in self.entries()
        ]

    def socket(self):
        return Path([e for e in self.entries() if e["cmd"] == "tdo"][-1]["env"]["TWYDO_SOCKET"])

    def test_builds_stops_then_opens(self):
        self.run_try()
        self.assertEqual(self.calls(), ["cargo", "tdo daemon stop", "tdo"])
        self.run_try()
        self.assertEqual(self.calls()[3:], ["cargo", "tdo daemon stop", "tdo"])
        for e in self.entries()[4:]:
            self.assertEqual((e["build"], e["path"]), (2, str(self.data / "bin/tdo")))

    def test_isolates_tdo_but_not_cargo(self):
        self.run_try()
        self.run_try("export-json")
        for e in self.entries():
            if e["cmd"] == "cargo":
                own = {k: self.env.get(k) for k in TDO_ENV}
                self.assertEqual(e["env"], own)
                continue
            self.assertEqual(e["env"]["HOME"], str(self.data / "home"))
            self.assertEqual(e["env"]["XDG_CONFIG_HOME"], str(self.data / "config"))
            self.assertEqual(e["env"]["XDG_STATE_HOME"], str(self.data / "state"))
            self.assertEqual(e["env"]["TWYDO_NOTIFIER"], "off")
            self.assertNotEqual(e["env"]["TWYDO_SOCKET"], self.env["TWYDO_SOCKET"])

    def test_config(self):
        self.run_try()
        with (self.data / "config/twydo/config.toml").open("rb") as f:
            self.assertEqual(
                tomllib.load(f),
                {
                    "vdir": str(self.data / "vdir"),
                    "storage": {"format": "new"},
                    "daemon": {"unit_warning": False},
                },
            )

    def test_keeps_list_preferences(self):
        self.run_try()
        config = self.data / "config/twydo/config.toml"
        config.write_text(config.read_text() + "\n[lists.inbox]\narchived = true\n")
        self.run_try()
        self.assertIn("archived", config.read_text())
        self.run_try("--reset")
        self.assertNotIn("archived", config.read_text())

    def test_moved_worktree(self):
        self.run_try("--prepare")
        config = self.data / "config/twydo/config.toml"
        config.write_text(config.read_text().replace("a repo", "elsewhere"))
        self.log.write_text("")
        for args in ([], ["export-json"]):
            self.assertIn("--reset", self.run_try(*args, code=2).stderr)
            self.assertNotIn("tdo", " ".join(self.calls()))
        self.run_try("--reset")
        self.assertIn("a repo", config.read_text())

    def test_socket_directory_is_private(self):
        old = os.umask(0o022)
        self.addCleanup(os.umask, old)
        self.run_try()
        self.assertEqual(stat.S_IMODE(self.socket().parent.stat().st_mode), 0o700)

    def long_socket(self, name):
        self.use_root(self.tmp / name)
        self.run_try("--prepare")
        first = self.socket()
        self.assertTrue(str(first).startswith(f"/tmp/twydo-try-{os.getuid()}-"), first)
        self.addCleanup(shutil.rmtree, first.parent, ignore_errors=True)
        self.assertLessEqual(len(os.fsencode(first)), 100)
        self.run_try("--prepare")
        self.assertEqual(self.socket(), first)
        return first

    def test_long_path_uses_short_socket(self):
        self.long_socket("x" * 100)

    def test_path_length_is_counted_in_bytes(self):
        # A short base: macOS temporary directories are long enough to pass 100 characters.
        tmp = tempfile.TemporaryDirectory(dir="/tmp")
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name).resolve()
        self.long_socket("ż" * 30)
        self.assertLess(len(str(self.data / "run/tdo.sock")), 100)

    def test_unsafe_socket_directory(self):
        directory = self.long_socket("y" * 100).parent
        self.log.write_text("")
        directory.chmod(0o755)
        self.run_try("--prepare", code=2)
        directory.rmdir()
        target = self.tmp / "target"
        target.mkdir(mode=0o755)
        directory.symlink_to(target)
        self.addCleanup(directory.unlink)
        self.run_try("--prepare", code=2)
        self.run_try("export-json", code=2)
        self.assertNotIn("tdo", " ".join(self.calls()))
        self.assertEqual(stat.S_IMODE(target.stat().st_mode), 0o755)

    def test_keeps_data_between_runs(self):
        self.run_try()
        mine = self.data / "vdir/inbox/mine.ics"
        mine.write_text("x")
        self.run_try()
        self.assertTrue(mine.exists())

    def test_reset_reseeds(self):
        self.run_try()
        mine = self.data / "vdir/inbox/mine.ics"
        mine.write_text("x")
        marker = self.data / "state/marker"
        marker.parent.mkdir(exist_ok=True)
        marker.write_text("x")
        self.log.write_text("")
        self.run_try("--reset")
        self.assertEqual(self.calls(), ["cargo", "tdo daemon stop", "tdo"])
        self.assertFalse(mine.exists())
        self.assertFalse(marker.exists())
        self.assertTrue((self.data / "vdir/inbox/buy-stamps.ics").exists())

    def test_prepare_does_not_open(self):
        for args in (["--prepare"], ["--reset", "--prepare"], ["--prepare", "--reset"]):
            self.log.write_text("")
            self.run_try(*args)
            self.assertEqual(self.calls(), ["cargo", "tdo daemon stop"])

    def test_passes_commands_through(self):
        self.run_try("--prepare")
        (self.root / "target/debug/tdo").write_text("#!/bin/sh\nexit 9\n")
        self.log.write_text("")
        args = ["op", "add", "--title", "a b", "--list", "inbox"]
        self.run_try(*args)
        self.run_try(*args, code=3, TDO_EXIT="3")
        self.assertEqual([(e["cmd"], e["args"], e["build"]) for e in self.entries()], [("tdo", args, 1)] * 2)
        for args in (["status"], ["query", "is:open"], ["tags"], ["tui"], ["daemon", "ping"], ["daemon", "status"], ["daemon", "stop"]):
            self.run_try(*args)
            self.assertEqual(self.entries()[-1]["args"], args)

    def test_command_before_first_build(self):
        self.assertIn("mise run try", self.run_try("export-json", code=2).stderr)
        self.assertEqual(self.calls(), [])

    def test_refuses_other_commands(self):
        self.run_try("--prepare")
        self.log.write_text("")
        for line in (
            "daemon install",
            "daemon --detach uninstall",
            "daemon stop --detach",
            "daemon",
            "config init",
            "gateway push",
            "import",
            "sync",
            "op add --vdir /x",
            "op add --vdir=/x",
            "op add --socket /x",
            "op add --socket=/x",
            "--vdir /x",
            "status --freeze-check --config /x",
            "status --freeze-check --config=/x",
            "query --vdir /x",
            "query --socket=/x",
            "query --config /x",
            "tags --vdir /x",
            "backup list --from /x",
            "backup extract --from=/x --out target/try/new",
            "backup extract --from target/try/b --out /x",
            "backup extract --out target/try/../x",
            "--reset op",
            "nonsense",
        ):
            with self.subTest(line):
                self.run_try(*line.split(), code=2)
        self.assertEqual(self.calls(), [])

    def test_backup_folders_inside_the_test_data(self):
        self.run_try("--prepare")
        self.run_try("backup", "extract", "--from", "target/try/b", "--out=target/try/new")

    def test_failed_build_changes_nothing(self):
        self.run_try()
        before = tree(self.data)
        self.log.write_text("")
        self.run_try("--reset", code=None, FAIL_BUILD="1")
        self.assertEqual(self.calls(), ["cargo"])
        self.assertEqual(tree(self.data), before)

    def kept(self):
        return [tree(self.data / d) for d in ("vdir", "state", "config")]

    def test_failed_stop_keeps_data(self):
        self.run_try()
        lock = self.data / "state/twydo/vdirs/x/daemon.lock"
        lock.parent.mkdir(parents=True)
        lock.write_text("")
        before = self.kept()
        self.assertIn("moved", self.run_try("--reset", code=None, FAIL_STOP="1").stderr)
        self.assertEqual(self.kept(), before)
        with lock.open() as f:
            fcntl.flock(f, fcntl.LOCK_EX)
            self.run_try("--reset", code=None)
            self.assertEqual(self.kept(), before)
        self.run_try("--reset")

    def test_interrupted_seed_is_redone(self):
        junk = self.data / "vdir.new/junk"
        junk.parent.mkdir(parents=True)
        junk.write_text("x")
        self.run_try()
        self.assertTrue((self.data / "vdir/inbox/buy-stamps.ics").exists())
        self.assertFalse((self.data / "vdir/junk").exists())

    def test_failed_seed_keeps_data(self):
        self.run_try()
        (self.data / "state").mkdir(exist_ok=True)
        (self.data / "state/marker").write_text("x")
        before = self.kept()
        (self.root / "tools/demo_vdir.py").write_text("raise SystemExit(1)\n")
        self.run_try("--reset", code=None)
        self.assertEqual(self.kept(), before)

    def test_runs_from_another_directory(self):
        self.run_try(cwd="/")
        self.assertTrue((self.data / "vdir/inbox/buy-stamps.ics").exists())

    def test_cdpath_is_ignored(self):
        other = self.tmp / "other/tools"
        other.mkdir(parents=True)
        for value in (".", str(other.parent)):
            with self.subTest(value):
                p = subprocess.run(
                    ["tools/try.sh", "--prepare"],
                    cwd=self.root,
                    env={**self.env, "CDPATH": value},
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(p.returncode, 0, p.stderr)
                self.assertTrue((self.data / "vdir").is_dir())

    def test_equals_sign_in_path(self):
        self.use_root(self.tmp / "k=v")
        self.run_try()
        self.run_try("export-json")
        self.assertEqual(self.calls(), ["cargo", "tdo daemon stop", "tdo", "tdo export-json"])

    def test_tells_cargo_where_to_build(self):
        # Else cargo's own settings could put the build elsewhere and leave a stale one here.
        self.run_try()
        self.run_try(CARGO_TARGET_DIR="other")
        args = [e["args"] for e in self.entries() if e["cmd"] == "cargo"]
        self.assertEqual([a[a.index("--target-dir") + 1] for a in args], ["target", "other"])

    def test_cargo_target_dir(self):
        for value in (str(self.tmp / "elsewhere"), "other"):
            with self.subTest(value):
                self.run_try("--prepare", cwd="/", CARGO_TARGET_DIR=value)
                self.assertTrue((self.root / value / "debug/tdo").exists())
                self.assertFalse((self.root / "target/debug").exists())
                self.assertTrue((self.data / "vdir/inbox/buy-stamps.ics").exists())


if __name__ == "__main__":
    unittest.main()
