#!/usr/bin/env python3
"""A text drift must show the fixture diff and the exact recovery command."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


class ContractDriftTests(unittest.TestCase):
    def test_intended_help_change_has_an_actionable_diff(self):
        with tempfile.TemporaryDirectory(prefix="vega-contract-drift-") as temp:
            fixtures = Path(temp) / "fixtures"
            shutil.copytree(ROOT / "tests/cli-contracts", fixtures)
            fixture = fixtures / "vega-tui.json"
            data = json.loads(fixture.read_text())
            data["direct"]["help"]["stdout"] = "intended changed help text\n"
            fixture.write_text(json.dumps(data, indent=2) + "\n")
            binaries = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug"
            result = subprocess.run([sys.executable, str(ROOT / "scripts/cli-contracts.py"),
                                     "--bin-dir", str(binaries), "--fixtures-dir", str(fixtures)],
                                    cwd=ROOT, capture_output=True, text=True, timeout=60)
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            self.assertIn("nice -n 10 mise run contracts-refresh", result.stderr)
            self.assertIn("--- " + str(fixture), result.stderr)
            self.assertIn("+++ observed", result.stderr)
            self.assertIn('-      "stdout": "intended changed help text', result.stderr)
            self.assertIn('+      "stdout":', result.stderr)


if __name__ == "__main__":
    unittest.main()
