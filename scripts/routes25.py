"""按发行包运行界面子流程。流程编号不是验收格，完整覆盖由矩阵单独判断。"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import time

scripts=Path(__file__).resolve().parent
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('app',type=Path)
parser.add_argument('out',type=Path)
parser.add_argument('--route',choices=['gui-mouse','gui-keys','tui-mouse','tui-keys'])
parser.add_argument('--scenario',type=int,choices=range(1,17))
parser.add_argument('--only',choices=['tui','gui'])
args=parser.parse_args()
os.umask(0o077)
app=args.app.resolve(strict=True)
out=args.out.resolve();out.mkdir(exist_ok=True,parents=True)
flows={1:[1,3],2:[5],51:[5],52:[5],3:[2,4],4:[5,11,12,13],6:[6,16],7:[7],9:[9],91:[9],92:[9],93:[9]}

def run(pair):
    route,flow=pair
    gui=route.startswith('gui')
    exe=app/('taba-desktop' if gui else 'taba')
    binary=hashlib.sha256(exe.read_bytes()).hexdigest()
    name=f'{route}-{flow}'
    folder=out/name;folder.mkdir(exist_ok=False)
    mode='mouse' if route.endswith('mouse') else 'keyboard'
    if flow in (6,7,9,91,92,93) or (gui and flow in (1,51,52)):
        script='gui_engine25.py' if gui else 'engine_ui25.py'
        params=[mode]+([('zip' if flow==51 else '7z')] if flow in (51,52) else ['driver'] if flow==1 else ['create'] if flow==7 else ['batch'+str(flow)[1:]] if flow>=9 else [])
    else:
        script='gui_linux.py' if gui else 'pty_linux.py'
        params=[route,str(flow)]
    start=time.monotonic()
    p=sp.run([sys.executable,'-I',scripts/script,exe,folder,*params],capture_output=True,timeout=500)
    row=dict(route=route,flow=flow,returncode=p.returncode,seconds=round(time.monotonic()-start,2),elf=binary)
    if p.returncode==0:
        r=json.loads(p.stdout)
        assert r['elf']==binary
        assert r.get('keys' if mode=='mouse' else 'mouse')==0 and r.get('mouse' if mode=='mouse' else 'keys',0)>0
        row['result']=r
        if r.get('missing') or r.get('status','passed')!='passed':row['incomplete']=True
    else:
        # 只保留异常类型和脚本行号，不能将自由文本框或口令写入日志。
        partial=folder/'incomplete.json'
        if partial.exists():row['result']=json.loads(partial.read_bytes())
        lines=p.stderr.decode(errors='replace').splitlines()
        row['error']=[line.strip().split('line ')[-1].split(',')[0] for line in lines if script in line and 'line ' in line]
    (folder/'run.json').write_text(json.dumps(row,ensure_ascii=False,indent=2)+'\n')
    print(name,p.returncode,row.get('error',''),flush=True)
    return p.returncode or row.get('incomplete',False)

failed=False
ran=0
for ui in ('tui','gui'):
    if args.only and args.only!=ui:continue
    if ui=='gui' and not (app/'taba-desktop').exists():continue
    pairs=[(route,n) for route in (ui+'-mouse',ui+'-keys') if not args.route or route==args.route for n,ids in flows.items() if not args.scenario or args.scenario in ids]
    if ui=='gui':pairs=[pair for pair in pairs if pair[1] in (1,6,7,9,91,92,93,51,52)]
    else:pairs=[pair for pair in pairs if pair[1] not in (51,52)]
    ran+=len(pairs)
    with ThreadPoolExecutor(1 if ui=='gui' else 4) as pool:
        failed|=any(list(pool.map(run,pairs)))
if not ran:sys.exit(2)
if failed:sys.exit(1)
