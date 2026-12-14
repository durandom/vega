"""Private socket and PTY only; no live daemon, home or mux."""
import fcntl
import json
import os
import re
import select
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

binary = sys.argv[1]
unit = sys.argv[2] if len(sys.argv) > 2 else None

def run(command, env, trigger=None):
    master, slave = os.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 140, 0, 0))
    before = termios.tcgetattr(slave)
    process = subprocess.Popen(command, stdin=slave, stdout=slave, stderr=slave, env=env, start_new_session=True)
    output = bytearray()
    deadline = time.monotonic() + 10
    sent = False
    try:
        while process.poll() is None:
            if time.monotonic() >= deadline:
                raise AssertionError('PTY process timed out: ' + repr(output))
            if select.select([master], [], [], 0.05)[0]:
                output.extend(os.read(master, 65536))
            plain = re.sub(rb'\x1b\[[0-?]*[ -/]*[@-~]', b'', output).replace(b' ', b'')
            if trigger and not sent and trigger.replace(b' ', b'') in plain:
                os.write(master, b'q')
                sent = True
        # Drain terminal restore sequences after process exit.
        while select.select([master], [], [], 0.05)[0]:
            output.extend(os.read(master, 65536))
        assert process.returncode == 0, (process.returncode, output)
        after = termios.tcgetattr(slave)
        # Darwin may set the kernel-managed pending-input bit on canonical
        # mode restoration. It does not change the user's terminal settings.
        for attrs in (before, after):
            attrs[3] &= ~getattr(termios, 'PENDIN', 0)
        assert after == before, ('raw mode was not restored', command, before, after, output)
        assert b'\x1b[?1049l' in output, 'alternate screen was not restored'
        if trigger:
            assert sent, repr(output)
        return output
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        os.close(master)
        os.close(slave)

with tempfile.TemporaryDirectory() as root:
    env = dict(os.environ, HOME=root, XDG_RUNTIME_DIR=root, XDG_STATE_HOME=root, TERM='xterm-256color')
    if binary:
        run([binary], env, b'vegad not reachable')
    for mode in ('error', 'panic') if unit else ():
        fixture_env = dict(env, VEGA_TUI_RESTORE_FIXTURE=mode)
        run([unit, '--exact', 'screen::tests::terminal_restores_on_error_and_panic_fixture', '--nocapture'], fixture_env)

    if not binary:
        sys.exit(0)

    os.mkdir(os.path.join(root, 'vega'))
    endpoint = os.path.join(root, 'vega', 'vegad.sock')
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(endpoint)
    listener.listen()
    errors = []
    requests = []
    def peer():
        try:
            conn, _ = listener.accept()
            with conn, conn.makefile('rwb', buffering=0) as stream:
                for line in stream:
                    req = json.loads(line)
                    requests.append(req)
                    method = req['method']
                    if method == 'hello':
                        result = dict(schema=1, version='fixture', methods=[])
                    elif method == 'ui.register':
                        assert req['params']['can'] == ['toast']
                        result = dict(ui=1, sub=2)
                    elif method.endswith('.watch'):
                        result = dict(sub=1, snapshot=dict(rows=[], terminals=[]))
                    else:
                        result = dict(rows=[], version='fixture', mux='connected', broker='local')
                    stream.write((json.dumps(dict(id=req['id'], result=result)) + '\n').encode())
                    if method == 'machines.get':
                        # Make disconnect visible while the dashboard is open.
                        return
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as error:
            errors.append(error)
    thread = threading.Thread(target=peer, daemon=True)
    thread.start()
    run([binary], env, b'retrying (q quits)')
    thread.join(timeout=3)
    assert not thread.is_alive()
    assert not errors, errors
    assert any(r['method'] == 'machines.get' for r in requests)
    assert not any(r['method'] in ('ui.focus', 'ui.place') for r in requests)
    listener.close()

    # A second private endpoint verifies actual status-line rendering and the
    # receipt sent by the running UI, without involving a desktop notification.
    os.unlink(endpoint)
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(endpoint)
    listener.listen()
    received = threading.Event()
    def toast_peer():
        try:
            conn, _ = listener.accept()
            with conn, conn.makefile('rwb', buffering=0) as stream:
                for line in stream:
                    req = json.loads(line)
                    method = req['method']
                    if method == 'hello':
                        result = dict(schema=1, version='fixture', methods=[])
                    elif method == 'ui.register':
                        result = dict(ui=1, sub=2)
                    elif method.endswith('.watch'):
                        result = dict(sub=1, snapshot=dict(rows=[], terminals=[]))
                    else:
                        result = dict(rows=[], version='fixture', mux='connected', broker='local')
                    stream.write((json.dumps(dict(id=req['id'], result=result)) + '\n').encode())
                    title = None
                    request_id = 41
                    if method == 'machines.get':
                        title = 'TOAST_FROM_VEGAD'
                    if method == 'ui.event' and req['params'].get('request') == 41:
                        assert req['params']['event'] == 'done'
                        assert 'error' not in req['params']
                        received.set()
                        title = 'RECEIPT_CONFIRMED'
                        request_id = 42
                    if title:
                        event = dict(event='ui.toast', sub=2, data=dict(request=request_id, title=title, body='rendered'))
                        stream.write((json.dumps(event) + '\n').encode())
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as error:
            errors.append(error)
    thread = threading.Thread(target=toast_peer, daemon=True)
    thread.start()
    output = run([binary], env, b'RECEIPT_CONFIRMED')
    assert b'TOAST_FROM_VEGAD' in output
    assert received.is_set(), 'visible toast was not acknowledged'
    thread.join(timeout=3)
    assert not thread.is_alive()
    assert not errors, errors
    listener.close()
