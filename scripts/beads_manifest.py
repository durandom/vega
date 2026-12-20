"""Compare a reviewed cutover plan with a restore receipt. Reads two JSON files only."""
import json
import re
import sys
from pathlib import Path


class Blocked(ValueError):
    pass


def require(ok, reason):
    if not ok:
        raise Blocked(reason)


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate JSON field")
    return result


def load(path):
    return json.loads(Path(path).read_text(encoding="utf-8"), object_pairs_hook=unique)


def name(value):
    return isinstance(value, str) and value.strip() and value == value.strip()


def hash_id(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-v]{32}", value)


def digests(values, keys):
    require(set(values) == set(keys) and all(
        isinstance(v, str) and re.fullmatch("[a-f0-9]{64}", v) for v in values.values()
    ), "missing or invalid content or service digest")


def ancestors(history, head):
    # Traverse only from the restored main tip. A detached commit in the
    # export or in a different branch is not evidence of reconciliation.
    seen, active, stack = set(), set(), [(head, False)]
    while stack:
        tip, leaving = stack.pop()
        if leaving:
            active.remove(tip)
            seen.add(tip)
        elif tip not in seen:
            require(hash_id(tip) and tip in history, "incomplete main ancestry")
            require(tip not in active, "cycle in main ancestry")
            parents = history[tip]
            require(isinstance(parents, list) and len(set(parents)) == len(parents),
                    "invalid parent list")
            active.add(tip)
            stack.append((tip, True))
            stack.extend((parent, False) for parent in parents)
    return seen


def check_db(spec, receipt, locations, identities):
    target = spec["target"]
    ident, refs = target["identity"], target["refs"]
    require(set(ident) == {"project", "project_id", "prefix"} and all(map(name, ident.values())),
            "missing database identity")
    for field in ("project", "project_id"):
        key = (field, ident[field])
        require(key not in identities, "ambiguous database assignment")
        identities.add(key)
    require(hash_id(target["root"]) and all(
        re.fullmatch(r"(heads|tags)/.+", ref) and hash_id(tip) for ref, tip in refs.items()
    ), "invalid target refs or root")
    digests(target["content"], ("issues", "notes", "edges", "counters"))
    require(receipt["target"] == target, "restored identity, refs, root or content changed")
    require(receipt["clean"] is True, "unclean restore")
    for phase in ("pre_sync", "resync"):
        require(type(receipt[phase]) is int and receipt[phase] == 0, "backup procedure failed")
    sources = spec["sources"]
    require(sources and set(sources) == set(receipt["sources"]), "source inventory mismatch")
    history = receipt["history"]
    reachable = ancestors(history, refs["heads/main"])
    for key, source in sources.items():
        proof = receipt["sources"][key]
        location = (source["host"], source["location"])
        require(name(key) and all(map(name, location)) and location not in locations,
                "missing or duplicate source location")
        locations.add(location)
        require(proof["copy"] == source and source["identity"] == ident, "wrong cold copy")
        for ref, tip in source["refs"].items():
            if ref != "heads/main":
                require(ref in refs and refs[ref] == tip, "lost or divergent secondary ref")
        tip, root = source["refs"]["heads/main"], source["root"]
        require(hash_id(root) and tip in reachable, "unreconciled source tip")
        # A dirty copy must have one preservation commit per changed root,
        # in order. Never infer that a later merge saved uncommitted work.
        for stage in ("staged", "working"):
            saved = proof[stage]
            require(hash_id(source[stage]) and saved["root"] == source[stage],
                    "preserved root mismatch")
            if root != saved["root"]:
                require(saved["tip"] in reachable and history[saved["tip"]] == [tip],
                        "missing preservation commit")
            else:
                require(saved["tip"] == tip, "unexpected preservation commit")
            tip, root = saved["tip"], saved["root"]


def check(plan, receipt):
    try:
        require(name(plan["generation"]) and plan["generation"] == receipt["generation"],
                "wrong generation")
        digests(plan["controls"], ("config", "grants", "branch_control"))
        require(plan["controls"] == receipt["controls"], "service configuration mismatch")
        ms = receipt["fence_ms"]
        require(type(ms) is int and 0 <= ms <= 10000 and receipt["timed_out"] is False,
                "invalid backup fence")
        for flag in ("writers_blocked", "transfers_drained", "sessions_drained"):
            require(receipt[flag] is True, "unconfirmed fence or drain")
        dbs = plan["databases"]
        require(dbs and set(dbs) == set(receipt["databases"]), "database inventory mismatch")
        locations, identities = set(), set()
        for db, spec in dbs.items():
            require(name(db), "missing database name")
            check_db(spec, receipt["databases"][db], locations, identities)
    except (KeyError, AttributeError, IndexError, TypeError) as error:
        raise Blocked("malformed or incomplete evidence") from error


def main(args):
    if len(args) != 2:
        print("usage: python3 scripts/beads_manifest.py PLAN.json RECEIPT.json", file=sys.stderr)
        return 2
    try:
        check(load(args[0]), load(args[1]))
    except Blocked as error:
        print(f"blocked: {error}", file=sys.stderr)
        return 1
    except (OSError, ValueError, RecursionError):
        print("blocked: unreadable or invalid JSON", file=sys.stderr)
        return 1
    print("restore matches reviewed manifest")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
