#!/usr/bin/python3
import json, os, sys
from pathlib import Path
request = json.loads(sys.stdin.readline())
assert request['method'] == 'terminal.get', request
path = Path(os.environ['HOME']) / 'terminal.json'
if path.exists():
    terminal = json.loads(path.read_text())
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':terminal}))
else:
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'error':{'code':-32000,'message':'unavailable'}}))
