#!/usr/bin/env python3
"""Exercise the complete portable installer with fake artifacts and a scratch home."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
WRAPPER = ROOT / "scripts/install-receipt.sh"


class ReceiptTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="vega-install space-")
        self.addCleanup(temp.cleanup)
        self.scratch = Path(temp.name)
        self.home = self.scratch / "home"
        self.tools = self.scratch / "tools"
        self.tools.mkdir()
        self.home.mkdir()
        # An allowlist makes missing Python/hash-tool tests independent of host tools.
        for name in ("sh", "cat", "dirname", "mkdir", "mktemp", "sed", "basename", "install",
                     "mv", "wc", "tr", "rm", "grep", "ln", "date"):
            (self.tools / name).symlink_to(shutil.which(name))
        # Bypass agent shims, which intentionally need another git on PATH.
        git_exec = Path(subprocess.check_output(["git", "--exec-path"], text=True).strip())
        real_git = git_exec.parents[1] / "bin/git"
        self.assertTrue(real_git.is_file(), str(real_git))
        (self.tools / "git").symlink_to(real_git)
        (self.tools / "python3").symlink_to(sys.executable)
        self.env = {"HOME": str(self.home), "PATH": str(self.tools)}
        for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
            self.env["XDG_" + kind + "_HOME"] = str(self.scratch / kind.lower())
        artifacts = self.scratch / "artifacts"
        artifacts.mkdir()
        entries = []
        for name, owner, body in [
            ("vega-post", "plugins/post", 'case "$*" in "relay status --json") echo \'{"running":false}\';; "relay check") exit "${FAKE_HEALTH_STATUS:-0}";; "--version"|"--help"|"--skill") exit 0;; *) exit 91;; esac'),
            ("vega-config", "plugins/config", "exit 0"),
            ("vega-lanista", "plugins/lanista", "exit 0"),
            ("vega", "vega", "exit 0"),
            ("git", "shims/git", "exit 0"),
        ]:
            path = artifacts / name
            if name == "vega":
                shutil.copyfile(ROOT / "target/debug/vega", path)
            else:
                path.write_text("#!/bin/sh\n" + body + "\n")
            path.chmod(0o755)
            entries.append({"package_id": "path+file://" + str(ROOT / owner) + "#0.1.0", "executable": str(path)})
        output = self.scratch / "cargo.json"
        output.write_text("\n".join(json.dumps(e, separators=(",", ":")) for e in entries) + "\n")
        self.built = self.scratch / "built"
        self.built.write_text("".join(e["package_id"] + " " + e["executable"] + "\n" for e in entries))
        self.cargo = self.tools / "cargo"
        self.cargo.write_text('#!/bin/sh\ncat "$FAKE_CARGO_OUTPUT"\n')
        self.cargo.chmod(0o755)
        self.env["FAKE_CARGO_OUTPUT"] = str(output)
        self.receipt = self.scratch / "state/vega/install-receipt.json"

    def install(self):
        return subprocess.run(["sh", str(ROOT / "scripts/install-cli.sh")], cwd=self.scratch,
                              env=self.env, capture_output=True, text=True)

    def record(self, *args):
        return subprocess.run(["sh", str(WRAPPER), *args], env=self.env, capture_output=True, text=True)

    def test_flat_install_repeat_and_workstation_append(self):
        foreign = self.home / ".local/bin/vega-foreign"
        foreign.parent.mkdir(parents=True)
        foreign.write_text("host owned")
        foreign_helper = self.home / ".agents/skills/browser/scripts/custom-helper"
        foreign_helper.parent.mkdir(parents=True)
        foreign_helper.write_text("host helper")
        for _ in range(2):
            result = self.install()
            self.assertEqual(result.returncode, 0, result.stderr)
            data = json.loads(self.receipt.read_text())
            records = {r["path"]: r for r in data["files"]}
            self.assertEqual(data["schema"], 1)
            self.assertEqual(data["prefix"], str(self.home / ".local"))
            binary = str(self.home / ".local/bin/vega-post")
            self.assertEqual(records[binary]["kind"], "executable")
            self.assertEqual(records[binary]["sha256"], hashlib.sha256((self.scratch / "artifacts/vega-post").read_bytes()).hexdigest())
            self.assertEqual(records[binary]["version"], data["commit"])
            self.assertIn(str(self.home / ".local/share/vega/shims/bin/git"), records)
            self.assertEqual(records[str(self.home / ".claude/skills/vega")]["target"], "../../.agents/skills/vega")
            self.assertEqual(records[str(self.scratch / "config/git/config")]["kind"], "shared-config")
            self.assertNotIn(str(foreign), records)
            self.assertNotIn(str(foreign_helper), records)
            self.assertEqual(foreign.read_text(), "host owned")
        before = self.receipt.read_bytes()
        # A build failure must neither publish a new receipt nor change an existing one.
        self.cargo.write_text("#!/bin/sh\nexit 3\n")
        self.assertEqual(self.install().returncode, 3)
        self.assertEqual(self.receipt.read_bytes(), before)
        wrapper = self.home / ".local/bin/hc-toolbox-shell"
        wrapper.write_text("wrapper")
        extension = self.scratch / "extension"
        extension.mkdir()
        (extension / "extension.js").write_text("extension")
        code = self.tools / "code"
        code.write_text('#!/bin/sh\nprintf "%s\\n" "$FAKE_EXTENSION"\n')
        code.chmod(0o755)
        self.env["FAKE_EXTENSION"] = str(extension)
        result = self.record("--workstation")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, "")
        records = {r["path"]: r for r in json.loads(self.receipt.read_text())["files"]}
        self.assertIn(binary, records)
        self.assertEqual(records[str(wrapper)]["kind"], "executable")
        self.assertEqual(records[str(extension / "extension.js")]["kind"], "editor-extension")

    def test_invalid_xdg_bases_use_home_defaults(self):
        for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
            self.env["XDG_" + kind + "_HOME"] = "relative" if kind in ("CONFIG", "DATA") else ""
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        receipt = self.home / ".local/state/vega/install-receipt.json"
        self.assertTrue(receipt.is_file())
        self.assertTrue((self.home / ".local/share/vega/install/current").is_symlink())
        self.assertTrue((self.home / ".config/direnv/lib/vega.sh").is_file())
        self.assertFalse((self.scratch / "relative").exists())

    def test_no_python_preserves_install_and_health_status(self):
        (self.tools / "python3").unlink()
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr.count("python3 missing; skipped optional install receipt"), 1)
        self.assertFalse(self.receipt.exists())
        self.assertTrue((self.home / ".local/bin/vega-post").is_file())
        result = self.record("--workstation")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(len(result.stderr.splitlines()), 1)
        self.env["FAKE_HEALTH_STATUS"] = "7"
        self.assertEqual(self.install().returncode, 7)

    def test_no_external_hash_tools(self):
        for name in ("shasum", "sha256sum", "openssl"):
            self.assertIsNone(shutil.which(name, path=self.env["PATH"]))
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(self.receipt.read_text())
        self.assertTrue(any("sha256" in r for r in data["files"]))

    def test_receipt_write_failure_preserves_install_and_workstation_status(self):
        # A directory occupying the receipt path reliably fails atomic publication,
        # including under root, while install.json remains writable as before.
        self.receipt.mkdir(parents=True)
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr.count("could not write optional install receipt; continuing"), 1)
        self.assertTrue((self.home / ".local/bin/vega-post").is_file())
        result = self.record("--workstation")
        self.assertEqual(result.returncode, 0)
        self.assertEqual(len(result.stderr.splitlines()), 1)
        self.env["FAKE_HEALTH_STATUS"] = "7"
        self.assertEqual(self.install().returncode, 7)

    @unittest.skipIf(os.geteuid() == 0, "root bypasses directory write permissions")
    def test_read_only_state_directory(self):
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        before = self.receipt.read_bytes()
        state = self.receipt.parent
        state.chmod(0o500)
        try:
            # Run the same wrapper used by both install entry points. Other install
            # writes to state (install.json) still retain their existing failures.
            result = self.record("--binaries", str(self.built))
            self.assertEqual(result.returncode, 0)
            self.assertEqual(len(result.stderr.splitlines()), 1)
            self.assertIn("could not write optional install receipt; continuing", result.stderr)
            self.assertEqual(self.receipt.read_bytes(), before)
            result = self.record("--workstation")
            self.assertEqual(result.returncode, 0)
            self.assertEqual(len(result.stderr.splitlines()), 1)
        finally:
            state.chmod(0o700)


if __name__ == "__main__":
    unittest.main()
