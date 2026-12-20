"""Portable checks. The optional Dolt drill exercises the same validator on real histories."""
from copy import deepcopy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from beads_manifest import Blocked, check


class ManifestTests(unittest.TestCase):
    def setUp(self):
        base, local, staged, working, remote, merged = (c * 32 for c in "abcdef")
        identity = dict(project="example/project", prefix="ex", project_id="one")
        controls = dict.fromkeys(("config", "grants", "branch_control"), "0" * 64)
        content = dict.fromkeys(("issues", "notes", "edges", "counters"), "1" * 64)

        def source(host, tip, root):
            return dict(host=host, location="/repo/.git", identity=identity.copy(),
                        refs={"heads/main": tip, "tags/base": base},
                        root=root, staged=root, working=root)

        sources = {"clone": source("a", local, "1" * 32), "remote": source("b", remote, "2" * 32)}
        sources["clone"].update(staged="3" * 32, working="4" * 32)
        target = dict(identity=identity, root="5" * 32, content=content,
                      refs={"heads/main": merged, "tags/base": base})
        self.plan = dict(generation="test", controls=controls,
                         databases={"DEMO": dict(sources=sources, target=target)})
        proofs = {}
        for key, s in sources.items():
            proofs[key] = dict(copy=deepcopy(s),
                               staged=dict(root=s["staged"], tip=staged if key == "clone" else remote),
                               working=dict(root=s["working"], tip=working if key == "clone" else remote))
        history = {merged: [remote, working], remote: [base], working: [staged],
                   staged: [local], local: [base], base: []}
        self.db = dict(target=deepcopy(target), clean=True, pre_sync=0, resync=0,
                       sources=proofs, history=history)
        self.receipt = dict(generation="test", controls=controls.copy(), fence_ms=10000,
                            timed_out=False, transfers_drained=True, sessions_drained=True,
                            writers_blocked=True, databases={"DEMO": self.db})
        check(self.plan, self.receipt)

    def test_incomplete_or_unfenced(self):
        for key, value in (("databases", {}), ("generation", "other"), ("controls", {}),
                           ("writers_blocked", False), ("sessions_drained", False),
                           ("transfers_drained", False), ("timed_out", True),
                           ("fence_ms", 10001), ("fence_ms", False), ("fence_ms", -1)):
            with self.subTest(key=key, value=value), self.assertRaises(Blocked):
                check(self.plan, dict(self.receipt, **{key: value}))
        for key in ("pre_sync", "resync", "clean", "history", "sources", "target"):
            with self.subTest(key=key), self.assertRaises(Blocked):
                db = dict(self.db, **{key: 1})
                check(self.plan, dict(self.receipt, databases={"DEMO": db}))

    def test_wrong_copy_or_lost_root(self):
        for path in (("sources", "remote"), ("sources", "clone", "copy", "location"),
                     ("sources", "clone", "copy", "refs", "heads/main"),
                     ("sources", "clone", "working", "tip"), ("sources", "clone", "staged", "root"),
                     ("target", "identity", "prefix"), ("target", "refs", "tags/base"),
                     ("target", "root"), *(("target", "content", table)
                                           for table in self.db["target"]["content"])):
            with self.subTest(path=path), self.assertRaises(Blocked):
                db = deepcopy(self.db)
                obj = db
                for key in path[:-1]:
                    obj = obj[key]
                del obj[path[-1]]
                check(self.plan, dict(self.receipt, databases={"DEMO": db}))

    def test_wrong_ancestry(self):
        # The detached tips are still present in the export.
        for child, parents in (("f", "e"), ("f", "edb"), ("d", "b"), ("c", "a"), ("a", "f")):
            with self.subTest(child=child, parents=parents), self.assertRaises(Blocked):
                db = deepcopy(self.db)
                db["history"][child * 32] = [p * 32 for p in parents]
                if parents == "edb":
                    db["history"]["c" * 32] = ["a" * 32]  # reachable but wrong parent
                check(self.plan, dict(self.receipt, databases={"DEMO": db}))

    def test_ambiguous_location_and_missing_secondary_ref(self):
        self.plan["databases"]["DEMO"]["sources"]["clone"]["host"] = "b"
        self.db["sources"]["clone"]["copy"]["host"] = "b"
        with self.assertRaises(Blocked):
            check(self.plan, self.receipt)
        self.plan["databases"]["DEMO"]["sources"]["clone"]["host"] = "a"
        self.db["sources"]["clone"]["copy"]["host"] = "a"
        for db in (self.plan["databases"]["DEMO"], self.db):
            del db["target"]["refs"]["tags/base"]
        with self.assertRaises(Blocked):
            check(self.plan, self.receipt)

    def test_cli_and_duplicate_keys(self):
        with tempfile.TemporaryDirectory() as tmp:
            plan, receipt = Path(tmp) / "plan.json", Path(tmp) / "receipt.json"
            command = [sys.executable, "-I", str(Path(__file__).with_name("beads_manifest.py")),
                       str(plan), str(receipt)]
            plan.write_text(json.dumps(self.plan))
            self.assertEqual(subprocess.run(command[:-1], capture_output=True).returncode, 2)
            self.assertEqual(subprocess.run(command, capture_output=True).returncode, 1)
            receipt.write_text(json.dumps(self.receipt))
            self.assertEqual(subprocess.run(command, capture_output=True).returncode, 0)
            receipt.write_text('{"generation":"old",' + json.dumps(self.receipt)[1:])
            self.assertEqual(subprocess.run(command, capture_output=True).returncode, 1)


if __name__ == "__main__":
    unittest.main()
