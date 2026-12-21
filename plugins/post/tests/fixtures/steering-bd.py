#!/usr/bin/python3
import os,json,sys
from pathlib import Path
root=Path(os.environ['HOME'])
p=root/'rows.json'
a=sys.argv[1:]
rows=json.loads(p.read_text())
if a[0]=='list':
 assert '--readonly' in a
 print(json.dumps(rows))
elif a[0]=='update':
 assert '--set-labels' not in a
 row=next(r for r in rows if r['id']==a[1])
 for i in range(2,len(a),2):
  flag,label=a[i:i+2]
  assert label.startswith('steer:')
  if flag=='--remove-label': row['labels']=[l for l in row['labels'] if l!=label]
  elif flag=='--add-label': row['labels'].append(label)
  else: raise Exception('unexpected mutation')
 p.write_text(json.dumps(rows))
 with (root/'updates').open('a') as f: f.write(json.dumps(a)+'\n')
 print('{}')
else: raise Exception('unexpected command')
