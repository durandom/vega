import json
import os
import pathlib
import sys
import time

home = pathlib.Path(os.environ['HOME'])
request = json.loads(sys.stdin.readline())
method = request['method']
with (home / 'mux-reads').open('a') as log:
    log.write(method + '\n')
if method == 'server.status':
    assert request['params'] == {}
    status = dict(core=dict(id='health-fixture', name='testhost'), version='0.1.19',
                  pid=92, uptime_ms=1000, holders=[], live=0, finished=0)
    print(json.dumps(dict(jsonrpc='2.0', id=request['id'], result=status)), flush=True)
    sys.exit(0)
if method != 'terminal.list':
    sys.exit(71)
mode = (home / 'mux-mode').read_text().strip()
if mode == 'stall':
    time.sleep(20)
if mode == 'error':
    reply = {'error': {'code': -1, 'message': 'unavailable'}}
elif mode == 'malformed':
    reply = {'result': {}}
else:
    reply = {'result': {'terminals': [], 'hidden_finished': 0, 'machines': []}}
reply.update({'jsonrpc': '2.0', 'id': request['id']})
print(json.dumps(reply), flush=True)
