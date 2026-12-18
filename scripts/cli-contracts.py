#!/usr/bin/env python3
"""Compare offline CLI contracts; --refresh deliberately replaces the fixtures."""
import argparse
import difflib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "tests/cli-contracts"
CASES = {"help": ["--help"], "skill": ["--skill"], "version": ["--version"],
         "unknown-command": ["contract-unknown-command"], "bad-flag": ["--contract-bad-flag"]}


def normalize(text, replacements):
    for value, label in replacements:
        text = text.replace(str(value), label)
    # Keep the program name, flag spelling, stream and status; erase only its build stamp.
    semver = r"\d+\.\d+\.\d+"
    stamp = (r"(?:debug build|(?:release, |at v" + semver
             + r", |\d+ commits? past v" + semver + r", )?(?:[a-f0-9]+|unknown)(?:, dirty)?)")
    text = re.sub(r"(?m)^(vega(?:-[a-z-]+)?) " + semver + r"(?:-dev)? \(" + stamp + r"\)$",
                  r"\1 <VERSION>", text)
    # argparse (vega service) titles this section differently before Python 3.10.
    text = text.replace("optional arguments:", "options:")
    return text.replace("\r\n", "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--refresh", action="store_true")
    parser.add_argument("--bin-dir", type=Path, help="use already built binaries (default: build debug workspace)")
    parser.add_argument("--fixtures-dir", type=Path, default=FIXTURES, help="fixture directory (also used for isolated drift tests)")
    args = parser.parse_args()
    metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--offline", "--locked", "--no-deps", "--format-version=1"], cwd=ROOT))
    names = sorted(t["name"] for p in metadata["packages"] for t in p["targets"]
                   if "bin" in t["kind"] and (t["name"] == "vega" or t["name"].startswith("vega-")))
    if args.bin_dir is None:
        subprocess.run(["cargo", "build", "--offline", "--locked", "--workspace", "--bins"], cwd=ROOT, check=True)
    binaries = (args.bin_dir or Path(metadata["target_directory"]) / "debug").resolve()
    failed = False
    with tempfile.TemporaryDirectory(prefix="vega-contracts-") as temp:
        scratch = Path(temp)
        bindir = scratch / "bin"
        bindir.mkdir()
        for name in names:
            (bindir / name).symlink_to(binaries / name)
        # service embeds a Python backend. No other host tools, plugins or session env leak in.
        (bindir / "python3").symlink_to(Path(sys.executable).resolve())
        env = {"PATH": str(bindir), "HOME": str(scratch / "home"), "TERM": "dumb",
               "COLUMNS": "80", "LINES": "24", "NO_COLOR": "1", "CLICOLOR": "0",
               "LC_ALL": "C", "TZ": "UTC"}
        for kind in ("CONFIG", "STATE", "CACHE", "DATA", "RUNTIME"):
            path = scratch / kind.lower()
            path.mkdir()
            env["XDG_" + kind + ("_DIR" if kind == "RUNTIME" else "_HOME")] = str(path)
        Path(env["HOME"]).mkdir()
        # Linux current_exe resolves the bin symlinks into the build dir, macOS keeps them:
        # map both to the scratch bin dir so fixtures match on either platform.
        replacements = [(binaries, "<SCRATCH>/bin"), (scratch, "<SCRATCH>"), (ROOT, "<REPO>")]
        expected_files = set()
        for name in names + ["vega api", "vega statusline"]:
            records = {}
            routes = {"direct": [str(bindir / name)]} if not name.startswith("vega ") else {}
            if name.startswith("vega-"):
                routes["umbrella"] = [str(bindir / "vega"), name[5:]]
            elif name.startswith("vega "):
                routes["umbrella"] = [str(bindir / "vega"), name[5:]]
            for route, command in routes.items():
                records[route] = {}
                for case, flags in CASES.items():
                    result = subprocess.run(command + flags, env=env, cwd=scratch,
                                            stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
                    records[route][case] = {
                        "argv": flags, "status": result.returncode,
                        "stdout": normalize(result.stdout.decode("utf-8"), replacements),
                        "stderr": normalize(result.stderr.decode("utf-8"), replacements)}
            filename = args.fixtures_dir / (name.replace(" ", "-") + ".json")
            expected_files.add(filename.name)
            actual = json.dumps(records, indent=2, ensure_ascii=False) + "\n"
            if args.refresh:
                filename.parent.mkdir(parents=True, exist_ok=True)
                filename.write_text(actual)
            else:
                previous = filename.read_text() if filename.exists() else ""
                if previous != actual:
                    failed = True
                    sys.stderr.writelines(difflib.unified_diff(previous.splitlines(True), actual.splitlines(True),
                                                             fromfile=str(filename), tofile="observed"))
        stale = {p.name for p in args.fixtures_dir.glob("*.json")} - expected_files
        if stale:
            raise SystemExit("Remove retired fixtures explicitly: " + ", ".join(sorted(stale)))
    if failed:
        raise SystemExit("CLI contract changed. Review the diff; refresh intentionally with nice -n 10 mise run contracts-refresh")
    print("cli-contracts: %d entries matched" % len(expected_files))


if __name__ == "__main__":
    main()
