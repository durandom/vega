"""Disposable Dolt rehearsal. No input paths, server, client credentials or network remotes."""
import hashlib
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from beads_manifest import Blocked, check, load, require

DATABASES = ("ALPHA", "BETA")
TABLES = ("issues", "notes", "edges", "counters")
CONTROLS = ("config", "grants", "branch_control")


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def dolt(repo, *args):
    require(repo.resolve().is_relative_to(root), "outside rehearsal")
    with subprocess.Popen(["dolt", *args], cwd=repo, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                          start_new_session=True) as process:
        groups.add(process.pid)
        try:
            stdout, stderr = process.communicate(timeout=30)
        except subprocess.TimeoutExpired:
            process.kill()
            process.communicate()
            raise
        require(process.returncode == 0, f"dolt {args[0]} failed: {stderr.strip()}")
        return stdout


def wait_for_helpers():
    # A Dolt SQL helper can outlive the CLI and still write in the scratch
    # home. Probe only our own process groups with signal zero before cleanup.
    deadline = time.monotonic() + 10
    while groups:
        for group in list(groups):
            try:
                os.killpg(group, 0)
            except ProcessLookupError:
                groups.remove(group)
        if groups:
            require(time.monotonic() < deadline, "Dolt helpers still running")
            time.sleep(0.05)


def sql(repo, query):
    data = dolt(repo, "sql", "-r", "json", "-q", query)
    return json.loads(data or "{}").get("rows", [])


def roots(repo):
    row, = sql(repo, """SELECT active_branch() AS branch, hashof('HEAD') AS tip,
        dolt_hashof_db('HEAD') AS root, dolt_hashof_db('STAGED') AS staged,
        dolt_hashof_db('WORKING') AS working""")
    require(row.pop("branch") == "main", "unexpected checked out branch")
    return row


def snapshot(repo, host, location):
    state = roots(repo)
    rows = sql(repo, """SELECT concat('heads/',name) AS refname, hash AS tip FROM dolt_branches
                        UNION ALL SELECT concat('tags/',tag_name),tag_hash FROM dolt_tags""")
    refs = {r["refname"]: r["tip"] for r in rows}
    require(refs["heads/main"] == state.pop("tip"), "HEAD moved")
    identity, = sql(repo, "SELECT * FROM identity_map")
    return dict(host=host, location=location, identity=identity, refs=refs, **state)


def clean(repo):
    counts = sql(repo, " UNION ALL ".join(
        "SELECT count(*) AS n FROM " + table for table in (
            "dolt_branches WHERE dirty", "dolt_status", "dolt_remotes",
            "dolt_conflicts", "dolt_constraint_violations")))
    return counts == [{"n": 0}] * 5


def target(repo):
    snap = snapshot(repo, "isolated", repo.name)
    content = {table: digest(sql(repo, f"SELECT * FROM {table} ORDER BY id")) for table in TABLES}
    return dict(identity=snap["identity"], refs=snap["refs"], root=snap["root"], content=content)


def history(repo):
    result = {}
    for row in sql(repo, "SELECT commit_hash,parent_hash FROM dolt_commit_ancestors"):
        parents = result.setdefault(row["commit_hash"], [])
        if row.get("parent_hash"):
            parents.append(row["parent_hash"])
    return result


def sync(repo, destination):
    rows = sql(repo, f"CALL DOLT_BACKUP('sync-url','{destination.as_uri()}')")
    require(rows == [{"status": 0}], "DOLT_BACKUP failed")
    return rows[0]["status"]


def integrate(repo, backup, fast_forward=False):
    # The only remotes are file backups created in this temporary directory.
    require(backup.resolve().is_relative_to(root), "not a scratch backup")
    dolt(repo, "remote", "add", "incoming", backup.as_uri())
    dolt(repo, "fetch", "incoming")
    if fast_forward:
        dolt(repo, "merge", "--ff-only", "incoming/main")
    else:
        dolt(repo, "merge", "--no-ff", "-m", "preserve both histories", "incoming/main")
    dolt(repo, "remote", "remove", "incoming")
    require(clean(repo), "unresolved reconciliation")


def preserve(cold, saved, source):
    copy = snapshot(cold, source["host"], source["location"])
    require(copy == source, "cold copy changed")
    shutil.copytree(cold, saved)
    proof = dict(copy=copy)
    for stage in ("staged", "working"):
        if roots(saved)["root"] != copy[stage]:
            dolt(saved, "commit", "-m" if stage == "staged" else "-Am", "preserve " + stage)
        row = roots(saved)
        require(row["root"] == copy[stage], "dirty changes lost")
        proof[stage] = dict(tip=row["tip"], root=row["root"])
    require(clean(saved), "dirty preservation copy")
    return proof


def insert(repo, table, i, value):
    sql(repo, f"INSERT INTO {table} VALUES ({i},'{value}')")


def prepare(db):
    # A reduced fixture schema keeps the row oracle independent of Dolt.
    depot = root / "fleet" / db / "remote"
    depot.mkdir(parents=True)
    dolt(depot, "init", "-b", "main")
    sql(depot, f"""CREATE TABLE identity_map(project VARCHAR(64) PRIMARY KEY,
        project_id VARCHAR(64), prefix VARCHAR(16));
        INSERT INTO identity_map VALUES ('example/{db}','identity-{db}','{db.lower()}');
        """ + ";".join(f"CREATE TABLE {t}(id int PRIMARY KEY, detail VARCHAR(64))" for t in TABLES))
    insert(depot, "issues", 1, "parent")
    dolt(depot, "commit", "-Am", "common base")
    dolt(depot, "tag", "base")
    dolt(depot, "branch", "archive")
    clone = shutil.copytree(depot, depot.parent / "clone")
    insert(depot, "issues", 2, "remote issue")
    dolt(depot, "commit", "-Am", "remote write")
    insert(clone, "issues", 3, "clone issue")
    dolt(clone, "commit", "-Am", "clone write")
    insert(clone, "notes", 1, "staged note on 3")
    dolt(clone, "add", "notes")
    insert(clone, "edges", 3, "parent 1")
    insert(clone, "counters", 1, "next 4")
    return dict(issues=[(1, "parent"), (2, "remote issue"), (3, "clone issue")],
                notes=[(1, "staged note on 3")], edges=[(3, "parent 1")], counters=[(1, "next 4")])


def reject(call, reason):
    try:
        call()
    except Blocked:
        print("blocked", reason)
        return
    raise RuntimeError("unexpected acceptance of " + reason)


def reconcile(db):
    sources, proof = {}, {}
    for key, host, location in (("remote", "titan", db), ("clone", "rhea", f"/fixture/{db}/.git")):
        original = root / "fleet" / db / key
        sources[key] = snapshot(original, host, location)
        cold = shutil.copytree(original, root / "cold" / db / key)
        proof[key] = preserve(cold, root / "saved" / db / key, sources[key])
    central = shutil.copytree(root / "saved" / db / "remote", root / "central" / "data" / db)
    exported = root / "incoming" / db
    sync(root / "saved" / db / "clone", exported)
    before = history(central)
    integrate(central, exported)
    return sources, proof, before


def controls(directory):
    require(all((directory / f).is_file() for f in CONTROLS), "missing service file")
    return {f: hashlib.sha256((directory / f).read_bytes()).hexdigest() for f in CONTROLS}


def expected(db, oracle):
    result = target(root / "central" / "data" / db)
    for table, rows in oracle.items():
        require(result["content"][table] == digest([dict(id=i, detail=v) for i, v in rows]),
                "reconciled rows differ from expected union")
    return result


class Fence:
    """Model the writer gate with an independent timer. No production service hooks."""
    def __init__(self):
        self.open = threading.Event()
        self.open.set()
        self.expired = threading.Event()

    def write(self, repo, i, value):
        require(self.open.is_set(), "writers fenced")
        insert(repo, "issues", i, value)
        dolt(repo, "commit", "-Am", "accepted write")

    def freeze(self, active):
        self.open.clear()
        require(not active, "writers or transfers still active")

    def capture(self, action, active, seconds=10):
        # A backup may lift only its own fence, never a migration freeze.
        previously_open = self.open.is_set()
        self.expired.clear()

        def release():
            self.expired.set()
            if previously_open:
                self.open.set()

        start = time.monotonic()
        timer = threading.Timer(seconds, release)
        self.open.clear()
        timer.start()
        try:
            require(not active, "writers or transfers still active")
            result = action()
        finally:
            if previously_open:
                self.open.set()
            timer.cancel()
            timer.join()
        ms = math.ceil((time.monotonic() - start) * 1000)
        require(not self.expired.is_set() and ms <= seconds * 1000, "generation timed out")
        return dict(writers_blocked=True, sessions_drained=True, transfers_drained=True,
                    timed_out=False, fence_ms=ms, **result)


def restore(generation, standby, plan):
    # Standby has its own data root and .doltcfg, with no listener or production routes.
    receipt = load(generation / "receipt.json")
    data = standby / "data"
    data.mkdir(parents=True)
    require({p.name for p in (generation / "data").iterdir()} == set(plan["databases"]),
            "incomplete generation")
    config = shutil.copytree(generation / ".doltcfg", standby / ".doltcfg")
    receipt["controls"] = controls(config)
    for db in DATABASES:
        dolt(data, "backup", "restore", (generation / "data" / db).as_uri(), db)
        repo = data / db
        receipt["databases"][db].update(target=target(repo), history=history(repo), clean=clean(repo))
    check(plan, receipt)
    return receipt


def backup(label, sources, proofs, oracle, fence, between=lambda: None):
    stage = root / ("unpublished-" + label)
    (stage / "data").mkdir(parents=True)
    dbs = {}
    for db in DATABASES:
        dbs[db] = dict(sources=proofs[db], pre_sync=sync(root / "central" / "data" / db, stage / "data" / db))
    between()
    service = root / "central" / ".doltcfg"

    def resync():
        reject(lambda: fence.write(root / "central" / "data" / "ALPHA", 99, "blocked"), "fenced writer")
        specs = {}
        for db in DATABASES:
            repo = root / "central" / "data" / db
            require(clean(repo), "dirty backup source")
            specs[db] = dict(sources=sources[db], target=expected(db, oracle[db]))
            dbs[db]["resync"] = sync(repo, stage / "data" / db)
        shutil.copytree(service, stage / ".doltcfg")
        return dict(generation=label, controls=controls(service), databases=specs)

    captured = fence.capture(resync, active=[])
    plan = {key: captured.pop(key) for key in ("generation", "controls", "databases")}
    plan_path = root / (label + ".json")
    plan_path.write_text(json.dumps(plan))
    (stage / "receipt.json").write_text(json.dumps(dict(generation=label, databases=dbs, **captured)))
    restore(stage, root / ("verify-" + label), plan)
    published = stage.rename(root / ("published-" + label))
    # Stand in for off-host transport, never modify the published generation.
    transfer = shutil.copytree(published, root / "titan" / "generations" / label)
    if label == "before":
        broken = shutil.copytree(transfer, root / "incomplete")
        shutil.rmtree(broken / "data" / "BETA")
        reject(lambda: restore(broken, root / "rejected", plan), "partial generation")
        changed = shutil.copytree(transfer, root / "wrong-grants")
        (changed / ".doltcfg" / "grants").write_text("different synthetic grants")
        reject(lambda: restore(changed, root / "mismatched", plan), "changed service grants")
    standby = root / "titan" / "standby" / label
    receipt = restore(transfer, standby, plan)
    receipt_path = root / (label + "-restored.json")
    receipt_path.write_text(json.dumps(receipt))
    check(load(plan_path), load(receipt_path))
    print(label, "verified two restored databases, fence ms", receipt["fence_ms"])
    return plan, receipt


def rehearse():
    require("dolt version 2.7.2" in dolt(root, "version").splitlines(), "requires Dolt 2.7.2")
    for key, value in (("metrics.disabled", "true"), ("user.name", "trial"),
                       ("user.email", "trial@example.org")):
        dolt(root, "config", "--global", "--add", key, value)
    oracle = {db: prepare(db) for db in DATABASES}
    service = root / "central" / ".doltcfg"
    service.mkdir(parents=True)
    for key in CONTROLS:
        (service / key).write_text("synthetic " + key)

    gate = Fence()
    reject(lambda: gate.capture(dict, ["transfer"]), "active transfer")
    reject(lambda: gate.capture(dict, ["session"]), "active SQL session")
    reject(lambda: gate.capture(lambda: gate.open.wait(2), [], 0.05), "backup watchdog")
    require(gate.expired.is_set() and gate.open.is_set(), "watchdog did not reopen")
    gate.freeze([])
    sources, proofs, divergent = {}, {}, {}
    for db in DATABASES:
        sources[db], proofs[db], divergent[db] = reconcile(db)
    plan, receipt = backup("before", sources, proofs, oracle, gate)
    demo = receipt["databases"]["ALPHA"]
    saved = demo["sources"].pop("clone")
    reject(lambda: check(plan, receipt), "missing clone")
    demo["sources"]["clone"] = saved
    # Test the original remote on its own merits, with matching HEAD but
    # without the clone's ancestry.
    remote = root / "cold" / "ALPHA" / "remote"
    plan["databases"]["ALPHA"]["target"] = demo["target"] = target(remote)
    demo["history"] = divergent["ALPHA"]
    reject(lambda: check(plan, receipt), "unmerged source history")

    for db in DATABASES:
        for key, src in sources[db].items():
            old = shutil.copytree(root / "cold" / db / key, root / "before" / db / key)
            require(snapshot(old, src["host"], src["location"]) == src, "before rollback failed")
    print("before reopening: restored original refs, staged and working roots")

    def accept(db, i):
        value = f"accepted {i}"
        gate.write(root / "central" / "data" / db, i, value)
        oracle[db]["issues"].append((i, value))

    require(not gate.open.is_set(), "backup released migration fence")
    gate.open.set()
    accept("ALPHA", 4)
    # BETA changes after the pre-sync. Only the fenced resync can include it.
    _, hourly = backup("hourly", sources, proofs, oracle, gate, lambda: accept("BETA", 4))
    accept("ALPHA", 5)
    gate.freeze([])
    plan, _ = backup("after", sources, proofs, oracle, gate)
    reject(lambda: check(plan, hourly), "stale hourly restore after a new write")
    # Also prove the changed target blocks an old receipt mislabeled as current.
    reject(lambda: check(plan, dict(hourly, generation=plan["generation"])),
           "relabeled hourly restore missing an accepted write")
    require(not gate.open.is_set(), "rollback freeze lost")
    for db in DATABASES:
        current = root / "central" / "data" / db
        restored = root / "titan" / "standby" / "after" / "data" / db
        require(target(current) == target(restored), "new central writes not in restore")
        export = root / "rollback" / db
        sync(restored, export)
        for key in sources[db]:
            old = shutil.copytree(root / "saved" / db / key, root / "after" / db / key)
            integrate(old, export, fast_forward=True)
            require(target(old) == plan["databases"][db]["target"], "after rollback lost writes")
    print("after reopening: all four copies include both histories and latest accepted writes")


if __name__ == "__main__":
    require(len(sys.argv) == 1, "this rehearsal takes no arguments")
    with tempfile.TemporaryDirectory(prefix="vega-dolt-drill-") as tmp:
        root = Path(tmp).resolve()
        env = dict(PATH=os.environ["PATH"], HOME=str(root), USER="trial", DOLT_ROOT_PATH=str(root),
                   DOLT_DISABLE_VERSION_CHECK="true", DO_NOT_TRACK="1")
        groups = set()
        try:
            rehearse()
        finally:
            wait_for_helpers()
