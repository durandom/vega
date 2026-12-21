#!/usr/bin/python3
import json, os, sys
from pathlib import Path
root=Path(os.environ['HOME'])
a=sys.argv[1:]
assert a == ['connect']
with open(root/'calls','a') as f: f.write(json.dumps(a)+'\n')
# Concurrent clients share a single core. Serialize its read-modify-write
# operations, including terminal id allocation, as the real core does.
if os.environ.get('TEST_PARALLEL_WT'):
 import fcntl
 lock=open(root/'core.lock','a')
 fcntl.flock(lock,fcntl.LOCK_EX)
state=root/'terminals.json'
ts=json.loads(state.read_text()) if state.exists() else {}
parent={'address':'t7','name':'parent','state':'live','pid':int(os.environ['TEST_PARENT_PID']),'status':{'app':'codex','state':'idle'},'cwd':str(root),'labels':{'herdr.space':'s1'}}
def save(): state.write_text(json.dumps(ts))
def err(kind):
 if request: print(json.dumps({'jsonrpc':'2.0','id':request['id'],'error':{'code':-32000,'message':kind,'data':{'kind':kind,'hint':'inspect target'}}}))
 else: print(json.dumps({'error':{'kind':kind,'message':kind,'hint':'inspect target'}}),file=sys.stderr)
 sys.exit(3)
def get(t):
 if t=='t7': return parent
 for v in ts.values():
  if v['address']==t or (v['name']==t and v['state']=='live'): return v
 err('not_found')
cmd=a[0]
request=None
def terminal(t):
 return dict(dict(argv=[],cwd=str(root),created_ms=0,screen='exact',cols=80,rows=24,labels={}),**t)
parent=terminal(parent)
def emit(v):
 if request and request['method']=='terminal.get':
  if os.environ.get('TEST_BROKEN')=='missing':
   v=dict(v);del v['cwd']
  elif os.environ.get('TEST_BROKEN')=='wrapped': v={'result':v}
 print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':v} if request else v))
if cmd=='connect':
 request=json.loads(sys.stdin.readline())
 if request['method']=='server.status':
  assert request['params']=={}
  if os.environ.get('TEST_STATUS_FAILURE'): err('unavailable')
  status=root/'core-status.json'
  if not status.exists(): err('method_not_found')
  emit(json.loads(status.read_text()))
  sys.exit(0)
 if request['method']=='terminal.list':
  assert request['params']=={}
  failure=os.environ.get('TEST_LIVE_FAILURE')
  if failure=='unavailable': err('unavailable')
  if failure=='timeout': err('timeout')
  if failure=='hang':
   import time
   time.sleep(20)
  if failure=='json': print('invalid JSON');sys.exit(0)
  if failure=='shape': emit({});sys.exit(0)
  if failure=='row': emit({'hidden_finished':0,'machines':[],'terminals':[parent,dict(parent,address='invalid-address')]});sys.exit(0)
  emit({'hidden_finished':0,'machines':[],'terminals':([] if os.environ.get('TEST_HIDE_PARENT') else [parent])+list(ts.values())})
  sys.exit(0)
 method=request['method']
 p=request['params']
 cmd=method.split('.')[1]
 if cmd=='get': a=['get',p['terminal']]
 elif cmd=='read': a=['read',p['terminal'],'--lines',str(p.get('lines',0))]
 elif cmd=='keys': a=['keys',p['terminal']]+p['keys']
 elif cmd=='send': a=['send',p['terminal'],p['text']]
 elif cmd=='label': a=['label',p['terminal']]+[k+'='+v for k,v in p['labels'].items()]
 elif cmd in ['kill','rm']: a=[cmd,p['terminal']]
 elif method=='machine.list': cmd='machine';a=['machine','ls']
 elif cmd=='exec': a=['exec','--on',p['on'],'--timeout',str(p['timeout']),'--']+p['argv']
 elif cmd=='run': pass
 else: raise AssertionError(method)
 if cmd!='run':
  with open(root/'calls','a') as f: f.write(json.dumps(a)+'\n')
if cmd=='run':
 p=request['params']
 with open(root/'calls','a') as f: f.write(json.dumps(['run',p])+'\n')
 # An explicit parent is resolved on the target, whereas caller is local
 # and hc forwards that link when launching on another machine.
 if p.get('on') and p.get('parent')=='t7': err('not_found')
 if os.environ.get('TEST_RUN_FAIL'): err('unavailable')
 if os.environ.get('TEST_REQUIRE_SETUP'): assert (Path(p['cwd'])/'.ready').exists()
 n=p['name']
 if any(t['name']==n and t['state']=='live' for t in ts.values()): err('name_taken')
 i='t'+str(int((root/'counter').read_text())+1 if (root/'counter').exists() else 8)
 (root/'counter').write_text(i[1:])
 if p.get('on'): i=p['on']+'/'+i
 labels=p['labels']
 if labels.get('vega.kind'):
  if p['argv'][0]=='direnv':
   assert labels['vega.kind'] in ['codex','pi','agy']
   assert p['argv'][:4]==['direnv','exec','.',labels['vega.kind']]
  else:
   assert p['argv'][0]==(os.environ.get('TEST_WINDOWS_EXE',labels['vega.kind'])) or p['argv'][0].endswith('hc-toolbox-shell')
 t=terminal({'address':i,'argv':p['argv'],'name':n,'state':'live','pid':int(os.environ['TEST_PARENT_PID']),'status':{'app':labels['vega.kind'],'state':'idle'} if labels.get('vega.kind') else None,'cwd':p['cwd'],'labels':labels,'turn':0})
 if p.get('on') and not p.get('no_parent'): t['parent']=p.get('parent') or p['caller']
 if os.environ.get('TEST_RUN_PARENT'): t['parent']=os.environ['TEST_RUN_PARENT']
 ts[i]=t;save()
 if p.get('on') and (root/'remote-home').exists():
  local=dict(t,address=i.split('/')[-1])
  (root/'remote-home/terminals.json').write_text(json.dumps({local['address']:local}))
 if os.environ.get('TEST_UNDELIVERED'): t['first_message']={'sent':False,'reason':'blocked'}
 emit(t)
elif cmd=='exec' and p['argv'][0] in ['/usr/bin/id','vega-post']:
 import base64
 assert p['on']=='triton'
 fault=os.environ.get('TEST_BUILDER_FAULT')
 rc=0
 if p['argv'][0]=='/usr/bin/id':
  assert p['argv']==['/usr/bin/id','-u']
  out=b'1001\n'
  if fault=='admin' or (fault=='changed' and (root/'checked').exists()): out=b'1000\n'
  if fault=='partial': out+=b'1000\n'
  if fault=='exit': rc=1
  (root/'checked').touch()
 else:
  assert p['argv']==['vega-post','relay','start','--require-builder']
  out=b''
  if fault=='relay': rc=1
 emit({'code':rc,'ms':1,'signal':None,'stderr':'','stdout':base64.b64encode(out).decode(),'timed_out':fault=='timeout','truncated':fault=='truncated'})
elif cmd=='exec' and a[a.index('--')+1]=='herdr-app':
 import base64, subprocess
 host=p['on']
 if host==os.environ.get('TEST_APP_HOST'):
  r=subprocess.run([str(root/'bin/herdr-app')]+p['argv'][1:],capture_output=True,env=dict(os.environ,TEST_REMOTE_APP=host))
  out,errb,rc=r.stdout,r.stderr,r.returncode
 else: out,errb,rc=b'',b'no Herdr window',1
 emit({'code':rc,'ms':1,'signal':None,'stderr':base64.b64encode(errb).decode(),'stdout':base64.b64encode(out).decode(),'timed_out':False,'truncated':False})
elif cmd=='exec' and p['argv'][0]=='python3':
 import base64, subprocess
 r=subprocess.run(p['argv'], input=base64.b64decode(p['input']), capture_output=True)
 failure=os.environ.get('TEST_LIVE_EXEC_FAILURE')
 out=b'bad JSON' if failure=='json' else b'[]' if failure=='short' else r.stdout
 emit({'code':1 if failure=='exit' else r.returncode,'ms':1,'signal':None,'stderr':base64.b64encode(r.stderr).decode(),'stdout':base64.b64encode(out).decode(),'timed_out':failure=='timeout','truncated':failure=='truncated'})
elif cmd=='exec':
 if os.environ.get('TEST_PREPARE_FAIL') or (os.environ.get('TEST_RECORD_FAILURE')=='unavailable' and a[a.index('--')+2]=='record-spawn'): err('unavailable')
 assert a[a.index('--')+1]=='vega-mux'
 assert a[a.index('--')+2] in ['prepare','mode','record-spawn']
 if (root/'remote-home').exists():
  import subprocess
  e=dict(os.environ, HOME=str(root/'remote-home'), PATH=str(root/'remote-home/bin')+':'+os.environ['PATH'])
  for k in ['HC_TERMINAL_ID','XDG_CONFIG_HOME','XDG_STATE_HOME']: e.pop(k,None)
  r=subprocess.run([os.environ['TEST_MUX_EXE']]+a[a.index('--')+2:],env=e,capture_output=True)
  out,errb,rc=r.stdout,r.stderr,r.returncode
 elif a[a.index('--')+2]=='record-spawn':
  import base64
  out,errb,rc=base64.b64decode(a[-1]),b'',0
 else:
  prepared={'schema':1,'trust':None}
  if '--require-builder' in a and os.environ.get('TEST_BUILDER_FAULT')!='old':
   cwd=a[a.index('--cwd')+1]
   if os.environ.get('TEST_BUILDER_FAULT')=='outside': cwd='/home/mhild/src/vega'
   prepared.update(builder_uid=1001,cwd=cwd)
  if os.environ.get('TEST_WINDOWS_EXE'):
   prepared.update(platform='windows',executable=os.environ['TEST_WINDOWS_EXE'],cwd=a[a.index('--cwd')+1])
  out,errb,rc=(json.dumps(prepared)+'\n').encode(),b'',0
 # machine.exec wraps the program's output: base64 stdout/stderr plus its exit code.
 import base64
 failure=os.environ.get('TEST_RECORD_FAILURE') if a[a.index('--')+2]=='record-spawn' else os.environ.get('TEST_MODE_FAILURE')
 if failure=='exit': rc=1
 elif failure=='old': out=b'mode: headed (t8 worker)\n'
 elif failure=='json': out=b'{}'
 elif failure=='base64': out=b'not json'
 elif failure=='mismatch': out=json.dumps({'schema':1,'mode':'headless','output':'mode: headless'}).encode()
 emit({'code':rc,'ms':1,'signal':None,'stderr':base64.b64encode(errb).decode(),'stdout':base64.b64encode(out).decode(),'timed_out':failure=='timeout','truncated':failure=='truncated'})
elif cmd=='get': emit(get(a[1]))
elif cmd=='label':
 t=get(a[1])
 for pair in a[2:]:
  k,v=pair.split('=',1)
  if v: t['labels'][k]=v
  else: t['labels'].pop(k,None)
 save();emit(t)
elif cmd=='machine':
 machines=json.loads(os.environ.get('TEST_MACHINES','{"machines":[]}'))
 if os.environ.get('TEST_BUILDER_FAULT')=='rebound' and (root/'checked').exists():
  machines['machines'][0]['id']='different-core'
 emit(machines)
elif cmd=='read':
 t=get(a[1]);q=os.environ.get('TEST_DIALOG','')
 sel=int((root/'selected').read_text()) if (root/'selected').exists() else 1
 text='recent output'
 if q=='trust': text='Do you trust the files in this folder?\n1. Yes, I trust this folder\n2. No, exit'
 elif q=='question' and not (root/'answered').exists(): text='Which colour?\n'+('❯' if sel==1 else ' ')+' 1. Red\n'+('❯' if sel==2 else ' ')+' 2. Blue\nEnter to select · ↑/↓ to navigate'
 emit({'text':text,'complete':True,'how':'screen'})
elif cmd=='keys':
 get(a[1])
 for k in a[2:]:
  if k=='down': (root/'selected').write_text('2')
  elif k=='enter': (root/'answered').touch()
 emit({'turn':0})
elif cmd=='send':
 t=get(a[1])
 if t['status']['state']=='blocked': err('blocked')
 emit({'turn':0})
elif cmd=='kill':
 t=get(a[1]);t['state']='finished';save();emit(t)
elif cmd=='rm': ts.pop(a[1],None);save();emit({'removed':a[1]})
else: err('unexpected_'+cmd)
