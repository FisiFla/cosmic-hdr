# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the distribution helpers without a GPU, VM, root or network."""

import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import mock_open, patch

ROOT = Path(__file__).resolve().parents[3]


class Scripts(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.env = dict(os.environ, HOME=str(self.root), PATH=tmp.name + os.pathsep + os.environ["PATH"],
                        REAL_GIT=shutil.which("git"), REAL_TAR=shutil.which("tar"))

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def execute(self, *args, **env):
        return subprocess.run(args, cwd=self.root, env={**self.env, **env}, text=True,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=15)

    def test_card_users(self):
        # Stand-ins for /proc use ordinary files linked to fake device nodes.
        script = (ROOT / "tools/distro/gpu.sh").read_text()
        users = script[script.index("users() {"):script.index("check() {")]
        self.write("holders", "systemctl() { echo 2; }\n" + users.replace("/proc/", "proc/") + "users card\n")
        for node in ["card", "other"]:
            self.write(node, "")
        for pid, node in enumerate(["card", "card", "other", "card"], 1):
            folder = self.root / "proc" / str(pid) / "fd"
            folder.mkdir(parents=True)
            (folder / "0").symlink_to(self.root / node)
        p = self.execute("bash", "holders")
        self.assertEqual(p.stdout, "4 (card)\n")

    def test_gpu_dispatch(self):
        # Omit the real device routines altogether. Exercise the actual lock,
        # timer, dispatch, status handling and restore bookkeeping with stubs.
        script = (ROOT / "tools/distro/gpu.sh").read_text()
        self.write("gpu", r"""
set -u
STATE=$HOME/state
GPU_LOG=$HOME/log
GPU=0000:01:00.0
GPU_MAX=3600
SELF=$0
id() { echo 0; }
flock() { [ "$CASE" != locked ]; }
cat() { echo unique; }
say() { echo "$*"; }
check() { [ "$CASE" != blocked ]; }
release() {
    echo release
    echo test-device > "$STATE/drivers"
    [ "$CASE" != partial ]
}
restore_driver() { echo return-device; [ "$CASE" != restore-failed ]; }
systemd-run() {
    case "$*" in
        *--scope*) [ "$CASE" != no-scope ] || return 7; shift 5; "$@" ;;
        *) [ "$CASE" != no-timer ] ;;
    esac
}
systemctl() {
    echo "$*"
    case "$*" in
        is-active*.timer) [ "$CASE" != inactive ] ;;
        is-active*.scope) [ "$CASE" = left-vm ] ;;
    esac
}
""" + script[script.index("discard_state() {"):])
        for case in ["blocked", "locked", "no-timer", "inactive"]:
            p = self.execute("bash", "gpu", "run", "true", CASE=case)
            self.assertNotEqual(p.returncode, 0, p.stdout)
            self.assertNotIn("release\n", p.stdout)
            self.assertNotIn("return-device", p.stdout)
            self.assertNotIn(".scope", p.stdout)
            self.assertFalse((self.root / "state").exists())
        for case, child, status in [("partial", 0, 1), ("no-scope", 0, 7),
                                    ("normal", 42, 42), ("left-vm", 0, 0),
                                    ("restore-failed", 42, 42), ("restore-failed", 0, 1)]:
            p = self.execute("bash", "gpu", "run", "sh", "-c", f"exit {child}", CASE=case)
            self.assertEqual(p.returncode, status, p.stdout)
            self.assertEqual(p.stdout.count("return-device"), 1, p.stdout)
            if case == "left-vm":
                self.assertIn("stop cosmic-hdr-gpu-unique.scope", p.stdout)
            if case == "restore-failed":
                self.assertIn("restore failed", p.stdout)
                # A stale timer must not take another run's card.
                p = self.execute("bash", "gpu", "restore", "stale", CASE="normal")
                self.assertNotIn("return-device", p.stdout)
                p = self.execute("bash", "gpu", "restore", CASE="normal")
                self.assertIn("return-device", p.stdout)
            p = self.execute("bash", "gpu", "restore", CASE="normal")
            self.assertEqual(p.returncode, 0, p.stdout)
            self.assertEqual(p.stdout, "")

    def test_power_probe_uses_the_selected_card_and_requires_known_state(self):
        power = runpy.run_path(str(ROOT / "tools/kms-state.py"))["output_power"]
        for mode, value in [("crtc-0", "1"), ("(null)", "0"), ("crtc-2", None)]:
            state = f"crtc[0]: crtc-0\n active=1\nconnector[1]: DP-1\n crtc={mode}\n"
            with patch("builtins.open", mock_open(read_data=state)) as opened:
                if value is None:
                    with self.assertRaises(SystemExit):
                        power("card1-DP-1", "nvidia-drm")
                else:
                    self.assertEqual(power("card1-DP-1", "nvidia-drm"), value)
                opened.assert_called_once_with("/sys/kernel/debug/dri/1/state")

    def test_sink_probe_only_checks_the_selected_ddc_adapter(self):
        probe = runpy.run_path(str(ROOT / "tools/sink-awake.py"))["main"]
        path = "/sys/class/drm/card1-HDMI-A-1/edid"
        with patch("sys.argv", ["sink-awake.py", "card1-HDMI-A-1"]), \
                patch("glob.glob", return_value=[path]) as paths, \
                patch("builtins.open", mock_open(read_data=b"x" * 128)), \
                patch.dict(probe.__globals__, has_scdc=lambda _: True), \
                patch("os.path.realpath", return_value="/sys/devices/i2c-9"), \
                patch("os.open", side_effect=OSError) as device, \
                patch("builtins.print"):
            self.assertEqual(probe(), 2)
            paths.assert_called_once_with(path)
            device.assert_called_once_with("/dev/i2c-9", os.O_RDWR)

    def test_dpms_detects_a_wakeup_during_colour_changes(self):
        # Source only the test steps. No VT switch, session, sudo or real CLI.
        self.write("dpms", r"""
rc=0
ROOT=$HOME BOX=$HOME SOCK=fake OUTPUT=card1-DP-1 VT_OTHER_OUTPUT=DP-2
CLI=profile
sleep() { :; }
snap() { :; }
timeout() {
    case $3 in on|off) echo "$3" > mode ;; esac
}
sudo() {
    [ "$CASE" != probe-failed ] || return 1
    [ "$2" = --power ] && [ "$3" = "$OUTPUT" ] || return 1
    if [ "$(cat mode)" = on ]; then echo 1; else echo 0; fi
}
hdr() { if [ "$CASE" = brightness ]; then echo on > mode; fi; }
profile() {
    if [ "$#" = 0 ]; then
        peak=700
        [ "$CASE" != stale ] || peak=800
        echo "$OUTPUT: HDR on"
        echo "    compositor: HDR is active, peak $peak nits"
    elif [ "$CASE" = icc ]; then
        echo on > mode
    fi
}
echo on > mode
. "$1"
exit "$rc"
""")
        command = ("bash", "dpms", ROOT / "tools/vt-steps-dpms.sh")
        self.assertEqual(self.execute(*command, CASE="ok").returncode, 0)
        for case in ["brightness", "icc", "probe-failed", "stale"]:
            self.assertNotEqual(self.execute(*command, CASE=case).returncode, 0, case)

    def test_vm_check(self):
        vm = self.write("tools/distro/vm.sh", (ROOT / "tools/distro/vm.sh").read_text())
        folder = Path("work/distro/vm/arch/gpu")
        guest = self.write(folder / "guest.txt", "ok sample\n")
        self.write("tools/patches.py", 'import os\nprint("40/40 patches match")\n'
                                      'raise SystemExit(int(os.getenv("COMPARE_EXIT", "0")))\n')
        self.write("tools/capture-bars.py", 'import os\nprint("12/12 as expected")\n'
                                           'raise SystemExit(int(os.getenv("BARS_EXIT", "0")))\n')
        check = ("bash", vm, "arch", "gpu-check")
        self.assertNotEqual(self.execute(*check).returncode, 0)
        for label in ["sdr", "pq", "default", "bars", "after"]:
            for ext in [".ppm", ".trace"]:
                self.write(folder / (label + ext), "sample")
        for label in ["pq", "bars"]:
            p = self.execute(*check)
            self.assertNotEqual(p.returncode, 0, p.stdout)
            self.assertIn("did not present a PQ surface", p.stdout)
            self.write(folder / (label + ".trace"), "set_tf_named(11)\n")
        p = self.execute(*check)
        self.assertEqual(p.returncode, 0, p.stdout)
        p = self.execute(*check, BARS_EXIT="1")
        self.assertNotEqual(p.returncode, 0, p.stdout)
        self.assertIn("FAIL HDR bars", p.stdout)
        p = self.execute(*check, COMPARE_EXIT="1")
        self.assertNotEqual(p.returncode, 0, p.stdout)
        self.assertIn("FAIL", p.stdout)
        for result in ["", "FAIL sample\n", "ok one\nFAIL two\n"]:
            guest.write_text(result)
            p = self.execute(*check)
            self.assertNotEqual(p.returncode, 0, p.stdout)
            self.assertIn("FAIL", p.stdout)

    def test_stock_release_check(self):
        text = (ROOT / "packaging/start-cosmic-hdr").read_text()
        for name, value in {"LIBDIR": self.root / "lib", "RELEASE": "1.12.0",
                            "RELEASE_COMMIT": "a" * 40, "BASE_COMMIT": "b" * 40}.items():
            text = text.replace(f"@{name}@", str(value))
        self.assertNotRegex(text, "@[A-Z_]+@")
        script = self.write("start-cosmic-hdr", text)
        self.write("lib/cosmic-comp", "#!/bin/sh\n").chmod(0o755)
        stock = self.write("start-cosmic", """#!/bin/sh
if [ "${1}" != "--in-login-shell" ]; then :; fi
exec /usr/bin/cosmic-session
""")
        comp = self.write("cosmic-comp", '#!/bin/sh\necho "cosmic-comp 1 (git commit $COMMIT)"\n')
        comp.chmod(0o755)
        for commit, said in [("a", "in step"), ("b", "in step"), ("c", "not the release")]:
            p = self.execute("sh", script, "--check", COMMIT=commit * 40,
                             COSMIC_HDR_STOCK_START=str(stock), COSMIC_HDR_STOCK_COMP=str(comp))
            self.assertEqual(p.returncode, 0, p.stdout)
            self.assertIn(said, p.stdout)
            self.assertIn("1.12.0", p.stdout)

    def test_archive_publication(self):
        # The git stand-in can write a valid tar stream and then fail.
        self.write("git", r"""#!/bin/sh
case "$3" in
    rev-parse) echo aabbcc ;;
    archive)
        "$REAL_TAR" -cf - -C "$HOME/files" . || exit 1
        [ "$CASE" != git-failed ] ;;
    log) echo 2026-01-01T00:00:00Z ;;
    *) exit 2 ;;
esac
""").chmod(0o755)
        self.write("tar", r"""#!/bin/sh
case " $* " in
    *" --sort=name "*)
        [ "$CASE" != tar-failed ] || exit 42
        # The production builder needs GNU tar. Strip GNU's reproducibility
        # flags only for this fixture when running with macOS tar.
        if [ "$(uname)" = Darwin ]; then
            dir=$2; shift 7
            exec "$REAL_TAR" -C "$dir" "$@"
        fi ;;
esac
exec "$REAL_TAR" "$@"
""").chmod(0o755)
        make = ("sh", ROOT / "packaging/make-source.sh", "1.0", "out")
        self.write("files/packaging/upstream", "fixture")
        archive = self.write("out/cosmic-hdr-1.0.tar.gz", "previous")
        for case in ["git-failed", "tar-failed", "missing-manifest"]:
            p = self.execute(*make, CASE=case)
            self.assertNotEqual(p.returncode, 0, p.stdout)
            self.assertEqual(archive.read_text(), "previous")
        self.write("files/Cargo.toml", "[workspace]")
        p = self.execute(*make, CASE="ok")
        self.assertEqual(p.returncode, 0, p.stdout)
        self.assertEqual(archive.read_bytes()[:2], b"\x1f\x8b")

    def test_monitor_only_accepts_pin_conflicts(self):
        # Simulate the fork and fetch results. Run real git merge-file on
        # the three versions the monitor and rebase helper would inspect.
        for script in ["try-rebase.sh", "merge-pin.sh"]:
            self.write("packaging/" + script, (ROOT / "packaging" / script).read_text())
        self.write("packaging/upstream", "".join(
            f"{name} branch repo base previous\n"
            for name in ["cosmic-comp", "smithay", "cosmic-settings"]))
        self.write("git", r"""#!/bin/sh
[ "$1" = -C ] || exec "$REAL_GIT" "$@"
dir=$2; shift 2
case "$1" in
    rev-parse)
        case "$*" in *FETCH_HEAD*) echo new ;; *) echo base ;; esac ;;
    fetch) exit 0 ;;
    rev-list) echo 1 ;;
    merge-base) [ "$4" = HEAD ] ;;
    merge-tree)
        [ "$dir" = "$HOME/cosmic-comp" ] || exit 0
        printf 'tree\n%s\n' "$FILES"; exit 1 ;;
    show) cat "$HOME/$2" ;;
    *) exit 2 ;;
esac
""").chmod(0o755)
        pin = 'smithay = { git = "https://github.com/smithay/smithay.git", rev = "abc" }\n'
        path = 'smithay = { path = "../smithay" }\n'
        source = 'source = "git+https://github.com/smithay/smithay.git?rev=abc#abc"\n'
        for ref, toml, lock in [("base", pin, source), ("HEAD", path, ""),
                                ("new", pin.replace("abc", "def"), source.replace("abc", "def"))]:
            self.write(ref + ":Cargo.toml", toml)
            self.write(ref + ":Cargo.lock", 'name = "smithay"\n' + lock + 'dependencies = []\n')
        check = ("sh", "packaging/try-rebase.sh", "master")
        p = self.execute(*check, FILES="Cargo.toml\nCargo.lock")
        self.assertEqual(p.returncode, 0, p.stdout)
        self.assertIn("except for the smithay pin", p.stdout)
        self.write("new:Cargo.lock", 'name = "smithay"\nsource = "other"\ndependencies = []\n')
        p = self.execute(*check, FILES="Cargo.lock")
        self.assertEqual(p.returncode, 1, p.stdout)
        self.write("HEAD:Cargo.toml", path + 'other = "2"\n')
        self.write("new:Cargo.toml", pin.replace("abc", "def") + 'other = "3"\n')
        p = self.execute(*check, FILES="Cargo.toml")
        self.assertEqual(p.returncode, 1, p.stdout)
        self.assertIn("CONFLICTS", p.stdout)
