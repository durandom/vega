#!/usr/bin/env python3
"""A single local framed hc connect peer. No terminal process is launched."""
import json
from pathlib import Path
import fcntl
import struct
import sys

assert sys.argv[1:] == ['connect']
source, sink = sys.stdin.buffer, sys.stdout.buffer

def frame(kind, data, channel=53):
    return struct.pack('<IBI', channel, kind, len(data)) + data

def take():
    channel, kind, length = struct.unpack('<IBI', source.read(9))
    return channel, kind, source.read(length)

def reply(req, **result):
    return json.dumps(dict(jsonrpc='2.0', id=req['id'], result=result)).encode()

hello = json.loads(source.readline())
assert hello['method'] == 'hello' and hello['params']['framed']
sink.write(reply(hello, framed=True, generation=1, version='test',
                 core=dict(name='local', id='fixture'), features=[], methods=['terminal.attach']) + b'\n')
sink.flush()
channel, kind, data = take()
assert (channel, kind) == (0, 0)
req = json.loads(data)
params = req['params']
assert req['method'] == 'terminal.attach'
pane = params['terminal']
assert params['caller'] == (None if pane == 't86' else 't1')
assert (params['cols'], params['rows']) == (80, 24)
assert params['resize_notifications'] and not params['history']
term = dict(address='t99' if pane == 't84' else pane, state='live', labels={}, argv=['sh'],
            cwd='/repo', created_ms=0, screen='exact', cols=80, rows=24)
if pane == 't87':
    lease = Path.home().joinpath('view.lock').open('w')
    fcntl.flock(lease, fcntl.LOCK_EX)
paint = b'x' * 16385 if pane == 't86' else b'\x00\xff\n\r'
sink.write(frame(0, paint))
sink.write(frame(0, reply(req, channel=53, terminal=term, resize_notifications=True,
                          automatic_input=True), channel=0))
if pane == 't83':
    sink.write(struct.pack('<IBI', 53, 0, 2**32-1))
    sink.flush()
    assert take() == (53, 1, struct.pack('<I', len(paint)))
    sys.exit(0)
if pane == 't84':
    sink.flush()
    sys.exit(0)
if pane == 't86':
    sink.flush()
    assert take() == (53, 1, struct.pack('<I', len(paint)))
    assert take() == (53, 0, b'y' * 16384)
    assert take() == (53, 0, b'y')
    assert take() == (53, 2, b'')
    Path.home().joinpath('t86.detached').touch()
    sys.exit(0)
packet = frame(0, b'after input')
if not params['observe']:
    sink.write(packet[:11])  # Interrupt a frame with input from the UI.
sink.flush()
assert take() == (53, 1, struct.pack('<I', len(paint)))
if pane == 't87':
    # Leave an incomplete frame open until the UI drops its socket.
    source.read()
    sys.exit(0)
if params['observe']:
    sink.write(frame(3, struct.pack('<HH', 115, 36)))
    sink.flush()
else:
    assert take() == (53, 0, b'\x00\x1b\xff')
    assert take() == (53, 3, struct.pack('<HH', 120, 45))
    sink.write(packet[11:])
    sink.flush()
    assert take() == (53, 1, struct.pack('<I', len(b'after input')))
    if pane == 't85':
        sink.write(frame(2, b'{"reason":"exited"}'))
        sink.flush()
        sys.exit(0)
assert take() == (53, 2, b'')
Path.home().joinpath(pane + '.detached').touch()
