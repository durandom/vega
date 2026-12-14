#!/usr/bin/env python3
"""Record install evidence only. Never resolve, remove or replace an installed path."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile


def describe(path, kind, version):
    path = Path(path).absolute()
    if path.is_symlink():
        return {"path": str(path), "kind": "symlink", "version": version,
                "target": os.readlink(path)}
    if path.is_file():
        return {"path": str(path), "kind": kind, "version": version,
                "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binaries", type=Path)
    parser.add_argument("--workstation", action="store_true")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    home = Path(os.environ["HOME"])
    if not home.is_absolute():
        parser.error("HOME must be absolute")

    def xdg(name, default):
        value = Path(os.environ.get(name, ""))
        return value if value.is_absolute() else default

    config = xdg("XDG_CONFIG_HOME", home / ".config")
    state = xdg("XDG_STATE_HOME", home / ".local/state") / "vega"
    commit = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()
    receipt = state / "install-receipt.json"
    records = {}
    if args.workstation:
        # Append workstation evidence to the portable install's receipt; no ownership decisions.
        records = {r["path"]: r for r in json.loads(receipt.read_text())["files"]}

    def add(path, kind="file"):
        record = describe(path, kind, commit)
        if record:
            records[record["path"]] = record

    if args.binaries:
        for line in args.binaries.read_text().splitlines():
            package, executable = line.split(" ", 1)
            dest = home / (".local/share/vega/shims/bin" if "/shims/" in package else ".local/bin")
            add(dest / Path(executable).name, "executable")
        for path in [home / ".local/share/vega/shims/activate.sh",
                     home / ".local/share/vega/githooks/wt-guard",
                     home / ".config/vega/git/hooks.gitconfig",
                     config / "direnv/lib/vega.sh", state / "install.json",
                     state / "config-evidence.json"]:
            add(path)
        # These files contain user-owned keys too; recording a hash does not claim whole-file ownership.
        for path in [config / "git/config", home / ".codex/hooks.json",
                     home / ".claude/settings.json", home / ".pi/agent/settings.json"]:
            add(path, "shared-config")
        for skill in ("vega", "browser"):
            add(home / ".agents/skills" / skill)
            add(home / ".claude/skills" / skill)
        add(home / ".pi/agent/extensions/dcg-guard.ts")
        add(home / ".pi/agent/extensions/dcg-guard.ts.vega-bak", "config-backup")
        add(config / "lanista/seats.json")
        add(config / "lanista/seats.json.vega-bak", "config-backup")
        browser = home / ".agents/skills/browser"
        add(browser / "SKILL.md")
        for name in ("ab", "chromium.sh", "launch.sh", "cleanup.sh"):
            add(browser / "scripts" / name)
        marketplace = home / ".local/share/vega/claude-marketplace"
        for name in (".claude-plugin/marketplace.json",
                     "plugins/vega-hooks/.claude-plugin/plugin.json",
                     "plugins/vega-hooks/hooks/hooks.json"):
            add(marketplace / name)
        for path in (home / ".codex/hooks.json", home / ".claude/settings.json",
                     home / ".pi/agent/settings.json"):
            add(path.with_name(path.name + ".vega-bak"), "config-backup")
    if args.workstation:
        add(Path(os.environ.get("HC_TOOLBOX_SHELL_BIN", home / ".local/bin")) / "hc-toolbox-shell", "executable")
        add(config / "herdr-core/config.toml", "shared-config")
        add(config / "herdr-app/programs.json", "shared-config")
        # VS Code owns unpacking the extension. Locate its installed files through its CLI.
        try:
            result = subprocess.run(["code", "--locate-extension", "vega.vega-vscode"],
                                    capture_output=True, text=True, timeout=15)
            extension = Path(result.stdout.strip())
            if result.returncode == 0 and extension.is_absolute() and extension.is_dir():
                for path in extension.rglob("*"):
                    add(path, "editor-extension")
        except (FileNotFoundError, subprocess.TimeoutExpired):
            pass
    state.mkdir(parents=True, exist_ok=True)
    payload = {"schema": 1, "commit": commit, "prefix": str(home / ".local"),
               "files": sorted(records.values(), key=lambda r: r["path"])}
    fd, pending = tempfile.mkstemp(prefix=".install-receipt-", dir=state)
    try:
        with os.fdopen(fd, "w") as stream:
            json.dump(payload, stream, indent=2)
            stream.write("\n")
        os.replace(pending, receipt)
    finally:
        if os.path.exists(pending):
            os.unlink(pending)


if __name__ == "__main__":
    main()
