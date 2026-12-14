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
