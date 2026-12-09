# Executed by an explicit Python interpreter, never a real core.
# The fake core of broker_outage.rs: two claude terminals. t1 closes once
# `$HOME/t1-closed` exists; t2 carries the role in `$HOME/t2-role`, if any.
# Every RPC method goes to `hc-calls`; the labels sent for t2 while vegad's
# state says local also go to `local-reports`.
import json, os, pathlib, sys
home = pathlib.Path(os.environ['HOME'])
assert sys.argv[1:] == ['connect']
request = json.loads(sys.stdin.readline())
p = request['params']
method = request['method']
def emit(v): print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':v}), flush=True)
def error(kind):
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'error':{'code':-32000,'message':kind,'data':{'kind':kind,'hint':'wait'}}}), flush=True)
    sys.exit(9)
def terminal(address, state):
    # A role another tool set on t2: vegad passes it on in its own labels.
    role = home/'t2-role'
    labels = {'vega.role':role.read_text()} if address == 't2' and role.exists() else {}
    return {'argv':[],'labels':labels,'created_ms':0,'screen':'exact','cols':80,'rows':24,'address':address,
            'state':'live','name':address,'cwd':'/','turn':0,'pid':int(os.environ.get('FAKE_PID','0')),
            'status':{'app':'claude-code','state':state}}
def terminals():
    closed = (home/'t1-closed').exists()
    return ([] if closed else [terminal('t1','idle')]) + [terminal('t2','working')]
def get(address):
    for t in terminals():
        if t['address'] == address: return t
    error('not_found')
with (home/'hc-calls').open('a') as f: f.write(method+' '+str(p.get('terminal',''))+'\n')
if method == 'events.subscribe':
    # No event stream: vegad polls terminal.list.
    sys.exit(1)
elif method == 'terminal.list': emit({'terminals':terminals(),'hidden_finished':0,'machines':[]})
elif method == 'terminal.get': emit(get(p['terminal']))
elif method == 'terminal.read':
    get(p['terminal'])
    emit({'text':'completed work','complete':True,'how':'screen'})
elif method == 'terminal.send':
    t = get(p['terminal'])
    with (home/'prompts').open('a') as f: f.write(json.dumps({'pane':p['terminal'],'text':p['text']})+'\n')
    emit({'started':True,'status':t['status']['state'],'turn':1})
elif method == 'terminal.label':
    t = get(p['terminal'])
    broker = home/'state/vega/post-relay-testhost.broker'
    if p['terminal'] == 't2' and broker.exists() and broker.read_text().startswith('local'):
        with (home/'local-reports').open('a') as f: f.write(json.dumps(p, sort_keys=True)+'\n')
    emit(t)
else: raise AssertionError(method)
