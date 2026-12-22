import json,subprocess,glob,os
meta=json.loads(subprocess.check_output(['cargo','metadata','--format-version','1','--offline','--filter-platform','x86_64-pc-windows-msvc'],encoding='utf-8'))
by={p['id']:p for p in meta['packages']}
nodes={n['id']:n for n in meta['resolve']['nodes']}
todo=list(meta['workspace_members']); seen=set()
while todo:
    i=todo.pop()
    if i in seen: continue
    seen.add(i)
    for d in nodes[i]['deps']:
        if any(k['kind'] is None for k in d['dep_kinds']): todo.append(d['pkg'])
out=['コトコメが使っている Rust の部品と、そのライセンス','']
missing=[]
for p in sorted((by[i] for i in seen if i not in meta['workspace_members']),key=lambda p:p['name']):
    d=os.path.dirname(p['manifest_path'])
    files=sorted(f for f in os.listdir(d) if f.upper().startswith(('LICENSE','LICENCE','COPYING','NOTICE','UNLICENSE')) and os.path.isfile(os.path.join(d,f)))
    out+=['='*72,f"{p['name']} {p['version']}  ({p['license']})",p.get('repository') or '']
    if not files: missing.append(f"{p['name']} ({p['license']})")
    for f in files:
        out+=['-'*72,f,open(os.path.join(d,f),encoding='utf-8',errors='replace').read().strip()]
apache=None
for i in seen:
    f=os.path.join(os.path.dirname(by[i]['manifest_path']),'LICENSE-APACHE')
    if os.path.isfile(f): apache=open(f,encoding='utf-8').read().strip(); break
out+=['='*72,'Apache License 2.0（声のモデル chibi-tts・chibi-yomi と、上の部品に適用）','',apache]
open('THIRD_PARTY_LICENSES.txt','w',encoding='utf-8-sig',newline='\r\n').write('\n'.join(out)+'\n')
print(len(seen),'件。ライセンス文のファイルがない物:',missing)
