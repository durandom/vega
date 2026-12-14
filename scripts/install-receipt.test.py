#!/usr/bin/env python3
"""Exercise the complete portable installer with fake artifacts and a scratch home."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


class ReceiptTests(unittest.TestCase):
    def test_flat_install_repeat_and_workstation_append(self):
        with tempfile.TemporaryDirectory(prefix="vega-install space-") as temp:
            scratch = Path(temp)
            home = scratch / "home"
            tools = scratch / "tools"
            tools.mkdir()
            home.mkdir()
            env = dict(os.environ, HOME=str(home), PATH=str(tools) + ":/usr/bin:/bin")
            # Keep Python available without inherited mise shims or real user tools.
            (tools / "python3").symlink_to(shutil.which("python3"))
            for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
                env["XDG_" + kind + "_HOME"] = str(scratch / kind.lower())
            artifacts = scratch / "artifacts"
            artifacts.mkdir()
            entries = []
            for name, owner, body in [
                ("vega-post", "plugins/post", 'case "$*" in "relay status --json") echo \'{"running":false}\';; "relay check") exit 0;; *) exit 91;; esac'),
                ("vega-config", "plugins/config", "exit 0"),
                ("vega-lanista", "plugins/lanista", "exit 0"),
                ("vega", "vega", "exit 0"),
                ("git", "shims/git", "exit 0"),
            ]:
                path = artifacts / name
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o755)
                entries.append({"package_id": "path+file://" + str(ROOT / owner) + "#0.1.0", "executable": str(path)})
            output = scratch / "cargo.json"
            output.write_text("\n".join(json.dumps(e, separators=(",", ":")) for e in entries) + "\n")
            cargo = tools / "cargo"
            cargo.write_text('#!/bin/sh\ncat "$FAKE_CARGO_OUTPUT"\n')
            cargo.chmod(0o755)
            env["FAKE_CARGO_OUTPUT"] = str(output)
            foreign = home / ".local/bin/vega-foreign"
            foreign.parent.mkdir(parents=True)
            foreign.write_text("host owned")
            foreign_helper = home / ".agents/skills/browser/scripts/custom-helper"
            foreign_helper.parent.mkdir(parents=True)
            foreign_helper.write_text("host helper")
            receipt = scratch / "state/vega/install-receipt.json"
            for _ in range(2):
                subprocess.run(["sh", str(ROOT / "scripts/install-cli.sh")], cwd=scratch,
                               env=env, check=True)
                data = json.loads(receipt.read_text())
                records = {r["path"]: r for r in data["files"]}
                self.assertEqual(data["schema"], 1)
                self.assertEqual(data["prefix"], str(home / ".local"))
                binary = str(home / ".local/bin/vega-post")
                self.assertEqual(records[binary]["kind"], "executable")
                self.assertEqual(records[binary]["sha256"], hashlib.sha256((artifacts / "vega-post").read_bytes()).hexdigest())
                self.assertEqual(records[binary]["version"], data["commit"])
                self.assertIn(str(home / ".local/share/vega/shims/bin/git"), records)
                self.assertEqual(records[str(home / ".claude/skills/vega")]["target"], "../../.agents/skills/vega")
                self.assertEqual(records[str(scratch / "config/git/config")]["kind"], "shared-config")
                self.assertNotIn(str(foreign), records)
                self.assertNotIn(str(foreign_helper), records)
                self.assertEqual(foreign.read_text(), "host owned")
            before = receipt.read_bytes()
            # A build failure must neither publish a new receipt nor change an existing one.
            cargo.write_text("#!/bin/sh\nexit 3\n")
            failed = subprocess.run(["sh", str(ROOT / "scripts/install-cli.sh")], env=env, capture_output=True)
            self.assertEqual(failed.returncode, 3)
            self.assertEqual(receipt.read_bytes(), before)
            wrapper = home / ".local/bin/hc-toolbox-shell"
            wrapper.write_text("wrapper")
            extension = scratch / "extension"
            extension.mkdir()
            (extension / "extension.js").write_text("extension")
            code = tools / "code"
            code.write_text('#!/bin/sh\nprintf "%s\\n" "$FAKE_EXTENSION"\n')
            code.chmod(0o755)
            env["FAKE_EXTENSION"] = str(extension)
            subprocess.run(["python3", str(ROOT / "scripts/install-receipt.py"), "--workstation"], env=env, check=True)
            records = {r["path"]: r for r in json.loads(receipt.read_text())["files"]}
            self.assertIn(binary, records)
            self.assertEqual(records[str(wrapper)]["kind"], "executable")
            self.assertEqual(records[str(extension / "extension.js")]["kind"], "editor-extension")


if __name__ == "__main__":
    unittest.main()
