#!/usr/bin/python3
"""Fake control CLI. Schemas came from read-only api describe, build 2275.
No unknown command, method, parameter or server/client action is accepted.
"""
import itertools, json, os, re, shlex, sys, time
from pathlib import Path
root = Path(os.environ['FAKE_REX_ROOT'])
schemas = json.loads((root / 'schemas.json').read_text())

def validate(v, schema):
    types = schema.get('type')
    if types:
        if isinstance(types, str): types = [types]
        kind = 'null' if v is None else 'boolean' if isinstance(v, bool) else 'integer' if isinstance(v, int) else 'string' if isinstance(v, str) else 'array' if isinstance(v, list) else 'object'
        assert kind in types, (kind, types, v)
    if 'enum' in schema: assert v in schema['enum'], v
    if isinstance(v, dict):
        assert all(k in v for k in schema.get('required', [])), (v, schema.get('required'))
        props = schema.get('properties', {})
        if schema.get('additionalProperties') is False: assert set(v) <= set(props), (v, props)
        for k, item in v.items():
            if k in props: validate(item, props[k])
    if isinstance(v, list):
        for item in v: validate(item, schema.get('items', {}))

def cfg(): return json.loads((root / 'control.json').read_text())
def save(c):
    p = root / ('control.%d' % os.getpid()); p.write_text(json.dumps(c)); p.replace(root / 'control.json')
def log(value):
    fd = os.open(str(root / 'requests'), os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    os.write(fd, (json.dumps(value) + '\n').encode()); os.close(fd)
def fail(code=1): sys.exit(code)

def process(c):
    name = c.get('program', 'codex')
    p = {'pid': c.get('pid', 123), 'user_id': 501, 'name': name, 'argv0': name, 'cwd': c.get('cwd', '/repo')}
    if c.get('unknown_cwd'): p.pop('cwd')
    return p
B = 'block:12345678-1234-1234-1234-123456789abc'
N = 'block:22345678-1234-1234-1234-123456789abc'
S = 'session:32345678-1234-1234-1234-123456789abc'
S2 = 'session:42345678-1234-1234-1234-123456789abc'

def row(c, bid):
    return {'block_id': bid, 'label': 'worker' if bid == B else 'shell', 'creator_name': c.get('creator', 'com.superlogical.terminal'), 'flavor': 'com.superlogical.terminal.shell', 'host_id': c.get('block_host', 'owner-files'), 'placement': 'detached' if bid == B else 'placed'}

def request(method, p, preparing=False):
    assert method in schemas, method
    if method.startswith('com.superlogical.terminal.'):
        assert set(p) == {'session_id', 'block_id', 'args'}, p
        validate(p['args'], schemas[method]['input'])
    else: validate(p, schemas[method]['input'])
    if not preparing: log({'method': method, 'params': p})
    c = cfg()
    if c.get('offline'): fail()
    if c.get('slow_method') == method: time.sleep(2)
    elif c.get('delay'): time.sleep(c['delay'])
    if c.get('fail_method') == method: fail(c.get('fail_code', 1))
    if 'block_id' in p and not c.get('alive', True) and p['block_id'] == B: fail(3)
    bid = p.get('block_id', B)
    if method == 'server.version': out = {'rex_version': '1.0.1', 'platform': 'linux_amd64', 'dirty': False, 'api_revision': c.get('revision', 31), 'api_min_revision': 0}
    elif method == 'server.status': out = {'pid': 123, 'host_id': 'owner-files', 'instance_id': c.get('instance', 'incarnation-one'), 'started_at': '2026-12-14T12:00:00Z', 'session_count': 2, 'exit_empty': False, 'config': {'generation': 1, 'hash': 'fixture'}}
    elif method == 'session.list': out = {'sessions': [{'session_id': S, 'label': 'vega'}, {'session_id': S2, 'label': 'native'}]}
    elif method == 'session.list_blocks':
        if c.get('failed_session') and p['session_id'] == S2: fail()
        out = {'blocks': [row(c, B)] if p['session_id'] == S and c.get('alive', True) else [row(c, N)] if p['session_id'] == S2 else []}
        if c.get('unclassified') and p['session_id'] == S2: out['blocks'][0].pop('creator_name')
    elif method == 'target.resolve':
        assert p['kinds'] == ['block'] and len(p['queries']) == 1 and 'context' not in p and 'scope' not in p
        query = p['queries'][0]
        if query == '9abc': out = {'results': [{'query': query, 'status': 'ambiguous', 'candidates': [{'kind': 'block', 'session_id': S, 'block_id': b, 'label': 'worker'} for b in [B, N]]}]}
        elif query in [B, N, 'worker', 'shell'] and (query in [N, 'shell'] or c.get('alive', True)):
            b = N if query in [N, 'shell'] else B
            out = {'results': [{'query': query, 'status': 'resolved', 'target': {'kind': 'block', 'session_id': S2 if b == N or c.get('moved') else S, 'block_id': b, 'label': 'worker'}}]}
        else: out = {'results': [{'query': query, 'status': 'not_found'}]}
    elif method == 'session.describe_block':
        if c.get('move_once') and p['session_id'] == S:
            c['moved'] = True; save(c); fail(3)
        out = {'block': row(c, bid)}
    elif method == 'session.create': out = {'session_id': S}
    elif method == 'session.new_block':
        assert p['options']['shell'] == 'none' and p['options']['exit']['on_completion'] is False
        assert isinstance(p['options']['command'], list) and p['options']['command']
        assert os.path.isdir(p['options']['cwd'])
        c['alive'] = True; c['finished'] = c.get('spawn_exit', False); save(c)
        if c.get('uncertain_spawn'): fail()
        if c.get('metadata_failure'):
            state = Path(os.environ['XDG_STATE_HOME']) / 'vega/mux-meta'
            (state / ('rex-' + B.encode().hex() + '.json')).mkdir()
        out = {'block_id': B, 'revision': 7}
    elif method == 'block.close':
        assert p.get('undoable') is False and p['block_id'] == B
        c['alive'] = False; save(c); out = {'block_id': B, 'revision': 8}
    elif method == 'block.event':
        assert p['event']['type'] in ['paste', 'key']
        if p['event']['type'] == 'key':
            validate(p['event']['payload'], schemas['client.key']['input']['properties']['key'])
            if c.get('partial'): fail()
        out = {}
    elif method.endswith('.process'):
        pc = dict(c, program='zsh') if bid == N else c
        proc = process(pc)
        out = {'last_exit': {'exit_code': c.get('exit_code', 3)} if c.get('finished') and bid == B else None, 'child': proc, 'foreground': proc}
    elif method.endswith('.program_status'):
        owner = {'pid': c.get('pid', 123), 'name': c.get('program', 'codex')}
        if c.get('stale_owner'): owner['pid'] += 1
        report = {'state': c.get('status', 'idle'), 'app': 'codex', 'owner': owner, 'updated_at': '2026-12-14T13:00:00Z'}
        if c.get('child_report'): report['id'] = 'task/child'
        out = {'records': [] if c.get('no_report') or bid == N else [report]}
    elif method.endswith('.title'): out = {'title': c.get('title', 'terminal') if bid == B else 'native shell'}
    elif method.endswith('.size'): out = {'columns': 5, 'rows': c.get('rows', 3), 'cell_width_px': 8, 'cell_height_px': 16, 'owner': None, 'desired': []}
    elif method.endswith('.format'):
        assert p['args']['trim'] is False and p['args']['unwrap'] is False and p['args']['format'] == 'text'
        text = c.get('screen', 'scroll\nwrap \nnext \n\n')
        out = {'content': text[:6], 'id': 42, 'total': len(text.encode()), 'eof': False}
    elif method.endswith('.blob_read'):
        text = c.get('screen', 'scroll\nwrap \nnext \n\n').encode(); off = p['args']['offset']
        assert p['args']['id'] == 42 and off == len(c.get('screen', 'scroll\nwrap \nnext \n\n')[:6].encode())
        out = {'id': 42, 'data': text[off:].decode(), 'total': len(text), 'eof': True}
    else: raise AssertionError(method)
    validate(out, schemas[method]['output'])
    return out

def prepare_reads():
    # One interpreter per fixture state, rather than one per inventory field.
    # Only pure reads are prepared. Dynamic/slow fixtures always use Python.
    original = (root / 'control.json').read_text()
    c = json.loads(original)
    if any(c.get(k) for k in ['slow_method', 'delay']): return
    reads = [(m, {}) for m in ['server.version', 'server.status', 'session.list']]
    for sid, bid in [(S, B), (S2, N), (S2, B)]:
        reads.append(('session.list_blocks', {'session_id': sid}))
        reads.append(('session.describe_block', {'session_id': sid, 'block_id': bid}))
        for m in ['process', 'title', 'program_status', 'size']:
            reads.append(('com.superlogical.terminal.' + m, {'session_id': sid, 'block_id': bid, 'args': {}}))
    for query in [B, N, 'worker', 'shell', '9abc']:
        reads.append(('target.resolve', {'kinds': ['block'], 'queries': [query]}))
    lines = ['if [ "$control" = %s ]; then' % shlex.quote(original), 'case "$7 $params" in']
    for method, params in reads:
        if c.get('move_once') and method == 'session.describe_block' and params['session_id'] == S:
            continue # This read deliberately moves the block; never prepare it.
        try: out = request(method, params, preparing=True)
        except (SystemExit, AssertionError): continue # Strict fallback owns failures.
        for keys in itertools.permutations(params):
            encoded = json.dumps({k: params[k] for k in keys}, separators=(',', ':'))
            lines.append('%s)' % shlex.quote(method + ' ' + encoded))
            lines.append('printf \'{"method":"%s","params":%%s}\\n\' "$params" >> "$FAKE_REX_ROOT/requests"' % method)
            lines.append('printf \'%%s\\n\' %s; exit 0 ;;' % shlex.quote(json.dumps(out)))
    lines.extend(['esac', 'fi'])
    # A concurrent state change must never publish replies under another state.
    if (root / 'control.json').read_text() == original:
        path = root / ('reads.%d' % os.getpid())
        path.write_text('\n'.join(lines) + '\n'); path.replace(root / 'reads.sh')

assert os.environ.get('REX_AUTOSTART') == '0'
assert not any(k in os.environ for k in ['REX_SERVER', 'REX_BLOCK', 'REX_SESSION', 'REX_CLIENT', 'REX_WINDOW'])
a = sys.argv[1:]
assert a[:3] == ['--autostart=false', '--color=never', '--timeout'] and re.fullmatch(r'\d+ms', a[3])
a = a[4:]
if a == ['events', '--all', '--json']:
    log({'stream': 'started'})
    offset = 0
    while True:
        if cfg().get('disconnect'): fail()
        path = root / 'events'
        if path.exists():
            lines = path.read_text().splitlines()
            for line in lines[offset:]:
                value = json.loads(line); print(json.dumps(value), flush=True)
            offset = len(lines)
        time.sleep(0.01)
elif len(a) == 4 and a[:2] == ['api', 'call'] and a[-1] == '-':
    out = request(a[2], json.load(sys.stdin))
    prepare_reads()
    print(json.dumps(out))
elif a == ['do', '-', '--json']:
    # Interpret only the adapter's literal calls, with an incarnation assertion.
    script = sys.stdin.read().splitlines()
    def decode(match):
        data = match.group(1)
        raw = bytes(int(data[i+1:i+4]) for i in range(0, len(data), 4))
        return json.dumps(raw.decode())
    def literal(encoded):
        encoded = re.sub(r'"((?:\\\d{3})*)"', decode, encoded)
        encoded = re.sub(r'\[("(?:\\.|[^"\\])*")\]=', r'\1:', encoded)
        encoded = re.sub(r'\[(\d+)\]=', r'"\1":', encoded)
        def arrays(v):
            if isinstance(v, dict):
                if v and all(k.isdigit() for k in v): return [arrays(v[str(i+1)]) for i in range(len(v))]
                return {k: arrays(x) for k, x in v.items()}
            return v
        return arrays(json.loads(encoded))
    assert script[0] == 'local owner = rex.call("server.status", {})'
    c = cfg()
    if c.get('swap_at_action'):
        c['instance'] = 'incarnation-two'; save(c)
    owner = request('server.status', {})
    match = re.fullmatch(r'assert\(owner.instance_id == (".*?") and owner.host_id == (".*?")\)', script[1])
    assert match
    if owner['instance_id'] != literal(match.group(1)) or owner['host_id'] != literal(match.group(2)): fail()
    out = {}
    for line in script[2:]:
        if line == 'return {}': continue
        match = re.fullmatch(r'(?:return )?rex.call\("([a-z_.]+)", (.*)\)', line)
        assert match, line
        assert match.group(1) in ['block.event', 'block.close', 'session.create', 'session.new_block']
        out = request(match.group(1), literal(match.group(2)))
    prepare_reads()
    print(json.dumps(out))
else: raise AssertionError(a)
