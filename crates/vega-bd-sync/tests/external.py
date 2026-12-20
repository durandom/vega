"""Integration probe for bd's direct SQL path. Only loopback and disposable homes."""
import json
import os
import secrets
import shutil
import socket
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path
from threading import Barrier


# Use a non-default loopback address so bd treats it as an external host.
HOST = "127.0.0.2"
PATH = os.pathsep.join(p for p in os.get_exec_path() if p.startswith("/") and "/shims" not in p)
BD = os.environ.get("BD_REAL") or shutil.which("bd", path=PATH)


def run(*args, data=b"", **env):
    return subprocess.run(args, input=data, capture_output=True, timeout=30, cwd=env["HOME"],
                          env=dict(base, **env))


def checked(p):
    if p.returncode:
        message = p.stderr.decode()
        for value in passwords.values():
            message = message.replace(value, "[redacted]")
        raise AssertionError(message)
    return p.stdout


def cert(name):
    """Only public certificates and the signing request reach disk."""
    def openssl(*cmd, data=b""):
        return checked(run("openssl", *cmd, data=data, HOME=str(root)))

    def key():
        return openssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256")

    ca, leaf = key(), key()
    openssl("req", "-new", "-x509", "-key", "/dev/stdin", "-subj", "/CN=probe CA",
            "-addext", "basicConstraints=critical,CA:TRUE", "-out", "ca.crt", data=ca)
    ip = "127.0.0.3" if name == "wrong-name" else HOST
    openssl("req", "-new", "-key", "/dev/stdin", "-subj", "/CN=probe",
            "-addext", "subjectAltName=IP:" + ip, "-out", "server.csr", data=leaf)
    openssl("x509", "-req", "-in", "server.csr", "-copy_extensions", "copy",
            "-CA", "ca.crt", "-CAkey", "/dev/stdin", "-set_serial", "1",
            "-days", "0" if name == "expired" else "1", "-out", "server.crt", data=ca)
    return leaf


@contextmanager
def server(name):
    directory = root / name
    directory.mkdir()
    with socket.socket() as sock:
        sock.bind((HOST, 0))
        port = str(sock.getsockname()[1])
    config = f"listener:\n  host: {HOST}\n  port: {port}\n  socket: {directory}/mysql.sock\n"
    if name != "plaintext":
        key = cert(name)
        if name == "expired":
            time.sleep(1.1)  # OpenSSL -days 0 expires at issuance (second precision).
        config += f"  require_secure_transport: true\n  tls_key: /dev/stdin\n  tls_cert: {root}/server.crt\n"
    else:
        key = b""
    (directory / "config.yaml").write_text(config)
    with subprocess.Popen(["dolt", "sql-server", "--config", "config.yaml"],
                          cwd=directory, env=base, stdin=subprocess.PIPE,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as process:
        try:
            process.stdin.write(key)
            process.stdin.close()
            for _ in range(200):
                assert process.poll() is None, "sql-server exited"
                try:
                    with socket.create_connection((HOST, int(port)), timeout=1):
                        break
                except OSError:
                    time.sleep(.05)
            else:
                raise AssertionError("sql-server never started")
            yield port
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()


def sql(query):
    # Feed SQL through stdin. Never echo account setup, even on a failed grant.
    p = run("dolt", "--host", HOST, "--port", port, "--user", "root",
            "sql", "-r", "json", data=(query + ";\n").encode(), DOLT_CLI_PASSWORD="",
            SSL_CERT_FILE=str(root / "ca.crt"),
            HOME=str(root))
    if "IDENTIFIED" in query:
        assert p.returncode == 0, "disposable account setup failed"
        return
    return checked(p).decode()


def checkout(name):
    path = root / "clients" / name
    path.mkdir(parents=True)
    checked(run("git", "init", "-q", HOME=str(path)))
    checked(run("git", "config", "beads.role", "maintainer", HOME=str(path)))
    return path


def bd(path, *args, **env):
    settings = dict(HOME=str(path), BEADS_ACTOR=path.name, BEADS_DOLT_SERVER_HOST=HOST,
                    BEADS_DOLT_SERVER_PORT=port, BEADS_DOLT_SERVER_USER=path.name,
                    BEADS_DOLT_SERVER_TLS="1", SSL_CERT_FILE=str(root / "ca.crt"))
    settings.update(env)
    settings.setdefault("BEADS_DOLT_PASSWORD", passwords[settings["BEADS_DOLT_SERVER_USER"]])
    return run(BD, *args, **settings)


def init(path, **env):
    return bd(path, "init", "--server", "--external", "--server-tls", "--server-host", HOST,
              "--server-port", port, "--server-user", "provision", "--database", "PROBE",
              "--prefix", "prb", "--non-interactive", "--stealth", "--skip-hooks",
              "--skip-agents", BEADS_DOLT_SERVER_USER="provision", **env)


def attach(user, **overrides):
    path = checkout(user)
    data = path / ".beads"
    data.mkdir(mode=0o700)
    meta = dict(metadata, dolt_server_user=user)
    meta.update(overrides)
    (data / "metadata.json").write_text(json.dumps(meta))
    return path


def attachment_probe():
    # Match the staged client's metadata and read-only identity query.
    data = root / "state" / ".beads"
    data.mkdir(parents=True)
    file = data / "metadata.json"
    expected = dict(metadata, dolt_server_user="alice")
    query = (Path(__file__).resolve().parents[1] / "src/central-identity.sql").read_text()
    previous = head()

    def probe():
        return bd(data, "sql", "--readonly", "--json", query, BEADS_DIR=str(data),
                  BEADS_DOLT_SERVER_USER="alice")

    file.write_text(json.dumps(expected))
    for _ in range(2):
        assert json.loads(checked(probe())) == [
            dict(db="PROBE", project_id=metadata["project_id"], prefix="prb")]
        assert json.loads(file.read_text()) == expected
        assert head() == previous and not rows("SELECT * FROM dolt_status")
    file.write_text(json.dumps(dict(expected, project_id="a" * 36)))
    denied(probe(), "PROJECT IDENTITY MISMATCH")
    assert head() == previous and not rows("SELECT * FROM dolt_status")
    assert not (data / "dolt").exists()
    print("fresh, repeated and mismatched identity probes preserved HEAD and the working set")


def rows(query):
    return json.loads(sql("USE PROBE; " + query)).get("rows", [])


def head():
    return rows("SELECT commit_hash FROM dolt_log LIMIT 1")[0]["commit_hash"]


def committed(previous):
    assert head() != previous, "HEAD did not advance"
    assert not rows("SELECT * FROM dolt_status"), "uncommitted changes after success"


def denied(p, message):
    assert p.returncode > 0 and message in p.stderr.decode(), "expected " + message


def reject_transport(client, name, message, **env):
    denied(init(checkout(name + "-init"), **env), message)
    denied(bd(client, "list", **env), message)
    assert not list(root.rglob("dolt-server.pid"))
    print("init and list rejected", name)


def account(name, grants):
    passwords[name] = secrets.token_hex(24)
    sql(f"CREATE USER '{name}'@'%' IDENTIFIED BY '{passwords[name]}'; "
        f"GRANT {grants} ON PROBE.* TO '{name}'@'%'")


def race(clients, commands):
    barrier = Barrier(2)

    def invoke(user):
        barrier.wait(timeout=10)
        return bd(clients[user], *commands(user))

    with ThreadPoolExecutor(2) as pool:
        return dict(zip(clients, pool.map(invoke, clients)))


def concurrent_writes(clients, number):
    previous = head()
    parent = checked(bd(clients["alice"], "create", f"parent {number}", "--silent")).decode().strip()
    committed(previous)
    assert json.loads(checked(bd(clients["bob"], "show", parent, "--json")))[0]["id"] == parent

    def issue():
        return rows("SELECT assignee, notes FROM issues AS OF 'HEAD' "
                    f"WHERE id='{parent}'")[0]

    previous = head()
    claims = race(clients, lambda _: ["update", parent, "--claim"])
    winners = [user for user, p in claims.items() if not p.returncode]
    assert len(winners) == 1 and issue()["assignee"] == winners[0]
    for user, result in claims.items():
        if user != winners[0]:
            denied(result, "already claimed")
    committed(previous)

    previous = head()
    children = race(clients, lambda user: ["create", user, "--parent", parent, "--silent"])
    accepted = {}
    for user, result in children.items():
        if result.returncode:
            denied(result, "already exists")
        else:
            child = result.stdout.decode().strip()
            assert child.startswith(parent + ".") and child not in accepted
            accepted[child] = user
    assert accepted
    counters = rows("SELECT last_child FROM child_counters AS OF 'HEAD' "
                    f"WHERE parent_id='{parent}'")
    assert int(counters[0]["last_child"]) >= max(int(i.rsplit(".", 1)[1]) for i in accepted)
    actual = rows("SELECT id, title FROM issues AS OF 'HEAD' "
                  f"WHERE id LIKE '{parent}.%'")
    assert {row["id"]: row["title"] for row in actual} == accepted
    edges = rows("SELECT issue_id FROM dependencies AS OF 'HEAD' "
                 f"WHERE type='parent-child' AND depends_on_issue_id='{parent}'")
    assert {row["issue_id"] for row in edges} == set(accepted)
    committed(previous)

    previous = head()
    notes = race(clients, lambda user: ["update", parent, "--append-notes", user])
    for result in notes.values():
        checked(result)
    assert sorted(issue()["notes"].splitlines()) == sorted(clients), "lost concurrent note"
    committed(previous)
    print("claim winner", winners[0], "children committed", len(accepted), "both notes committed")


def missing_grants(client):
    # This intentionally dirty case runs last in the disposable database.
    for missing in GRANTS:
        user = "without_" + missing.lower()
        account(user, ", ".join(g for g in GRANTS if g != missing))
        previous = head()
        p = bd(client, "create", user, "--silent", BEADS_DOLT_SERVER_USER=user)
        assert head() == previous
        if missing == "EXECUTE":
            assert p.returncode == 0 and b"post-tx dolt commit failed" in p.stderr
            assert rows("SELECT * FROM dolt_status WHERE table_name='issues'")
            assert rows(f"SELECT id FROM issues WHERE title='{user}'")
            assert not rows(f"SELECT id FROM issues AS OF 'HEAD' WHERE title='{user}'")
        else:
            denied(p, "1142")
            assert not rows("SELECT * FROM dolt_status")
        print("without", missing, "exit", p.returncode, "HEAD unchanged")


GRANTS = ["SELECT", "INSERT", "UPDATE", "DELETE", "EXECUTE"]
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    base = dict(HOME=tmp, USER="probe", PATH=PATH, DOLT_ROOT_PATH=tmp,
                DOLT_DISABLE_VERSION_CHECK="true", DO_NOT_TRACK="1")
    passwords = {}
    assert BD and b"bd version 1.3.4 " in checked(run(BD, "--version", HOME=tmp))
    for option, value in [("metrics.disabled", "true"), ("user.name", "tester"),
                          ("user.email", "test@example.org")]:
        checked(run("dolt", "config", "--global", "--add", option, value, HOME=tmp))
    assert b"dolt version 2.7.2" in checked(run("dolt", "version", HOME=tmp))

    with server("valid") as port:
        sql("CREATE DATABASE PROBE; CREATE DATABASE OTHER; CREATE TABLE OTHER.sentinel(id INT)")
        account("provision", "ALL PRIVILEGES")
        source = checkout("provision")
        checked(init(source))
        metadata = json.loads((source / ".beads/metadata.json").read_text())
        assert metadata["project_id"] and metadata["dolt_database"] == "PROBE"
        metadata.pop("dolt_server_port")
        previous = head()
        clients = {}
        for user in ["alice", "bob"]:
            account(user, ", ".join(GRANTS))
            clients[user] = attach(user)
            checked(bd(clients[user], "ready"))
        alice = clients["alice"]
        attachment_probe()
        reject_transport(alice, "untrusted", "unknown authority", SSL_CERT_FILE="/dev/null")
        reject_transport(alice, "wrong-password", "1045", BEADS_DOLT_PASSWORD=secrets.token_hex(24))
        denied(bd(attach("wrong-id", project_id="a" * 36), "list",
                  BEADS_DOLT_SERVER_USER="alice"), "PROJECT IDENTITY MISMATCH")
        denied(bd(alice, "sql", "SELECT * FROM OTHER.sentinel"), "Access denied")
        denied(bd(alice, "sql", "CREATE TABLE no_ddl (id INT)"), "1142")
        denied(bd(alice, "ready", BEADS_DOLT_SERVER_TLS="0"), "does not allow insecure")
        with socket.socket() as offline:
            offline.bind((HOST, 0))
            denied(bd(alice, "list", BEADS_DOLT_SERVER_PORT=str(offline.getsockname()[1])),
                   "connection refused")
        assert not list(root.rglob("dolt-server.pid"))
        assert head() == previous and not rows("SELECT * FROM dolt_status")
        for trial in range(3):
            concurrent_writes(clients, trial)
        missing_grants(alice)

    for name, message in [("wrong-name", "certificate is valid for"),
                          ("expired", "certificate has expired"),
                          ("plaintext", "does not support TLS")]:
        with server(name) as port:
            reject_transport(alice, name, message)
