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
parser.add_argument('--has-gui',action='store_true',help='发行包包含桌面界面')
parser.add_argument('--package-sha')
args=parser.parse_args()
if not __debug__:parser.error('验收禁止使用 Python 优化模式')
os.umask(0o077)
app=args.app.resolve(strict=True)
out=args.out.resolve();out.mkdir(exist_ok=True,parents=True)
flows={1:[1,3],2:[5],51:[5],52:[5],3:[2,4],4:[5,11,12,13],6:[6,16],7:[7],9:[9],91:[9],92:[9],93:[9]}

if args.package_sha:
    flows.update({i:[7] for i in range(70,80)})
    flows.update({301:[12],302:[8],303:[8]})
    flows.update({53:[5],54:[5],101:[1],102:[1],111:[11],131:[13],141:[14],142:[14],151:[15],161:[16],201:[2],202:[2]})
    flows.update({i:[i] for i in (8,10,11,12,13,14,15)})

def driver(route,flow):
    gui=route.startswith('gui')
    mode='mouse' if route.endswith('mouse') else 'keyboard'
    if flow in (301,302,303):
        script='gui_engine25.py' if gui else 'engine_ui25.py'
        return script,[mode,{301:'301',302:'salvage',303:'recovery-multiple'}[flow]]
    if flow in range(70,80) or flow in (8,10,12,14,15,101,102,111,131,141,142,151,161,201,202) or (gui and flow in (3,11,12,13,53,54)):
        script='gui_engine25.py' if gui else 'engine_ui25.py';params=[mode,str(flow)]
    elif flow in (6,7,9,91,92,93) or (gui and flow in (1,51,52)):
        script='gui_engine25.py' if gui else 'engine_ui25.py'
        params=[mode]+([('zip' if flow==51 else '7z')] if flow in (51,52) else ['driver'] if flow==1 else ['create'] if flow==7 else ['batch'+str(flow)[1:]] if flow>=9 else [])
    else:
        script='gui_linux.py' if gui else 'pty_linux.py'
        params=[route,str(flow)]
    if args.package_sha and flow==92:params=[mode,'batch2proof']
    return script,params

def run(pair):
    route,flow=pair
    gui=route.startswith('gui')
    exe=app/'taba'
    binary=hashlib.sha256(exe.read_bytes()).hexdigest()
    name=f'{route}-{flow}'
    folder=out/name;folder.mkdir(exist_ok=False)
    script,params=driver(route,flow)
    mode=params[0] if params[0] in ('mouse','keyboard') else ('mouse' if route.endswith('mouse') else 'keyboard')
    start=time.monotonic()
    try:
        p=sp.run([sys.executable,'-I',scripts/script,exe,folder,*params],capture_output=True,timeout=500)
    except sp.TimeoutExpired:
        p=sp.CompletedProcess([],124,b'',b'timeout')
    row=dict(route=route,flow=flow,returncode=p.returncode,seconds=round(time.monotonic()-start,2),elf=binary,launch='gui' if gui else 'tui')
    if args.package_sha:row['package_sha256']=args.package_sha
    if p.returncode==0:
        try:r=json.loads(p.stdout)
        except ValueError:r={}
        if not isinstance(r,dict):r={}
        if r.get('elf')!=binary or r.get('keys' if mode=='mouse' else 'mouse')!=0 or not r.get('mouse' if mode=='mouse' else 'keys'):
            row.update(returncode=1,error=['程序或输入计数不符'])
        row['result']=r
        if r.get('missing') or r.get('status','passed')!='passed':row['incomplete']=True
    else:
        # 只保留异常类型和脚本行号，不能将自由文本框或口令写入日志。
        partial=folder/'incomplete.json'
        if partial.exists():row['result']=json.loads(partial.read_bytes())
        lines=p.stderr.decode(errors='replace').splitlines()
        # Record only known exception classes, never the attached message.
        display_errors = ('DisplayConnectionError', 'ConnectionRefusedError', 'XauthError')
        row['display_errors'] = [kind for kind in display_errors
                                 if any(line.startswith((kind + ':', 'Xlib.error.' + kind + ':'))
                                        for line in lines)]
        row['error']=[line.strip().split('line ')[-1].split(',')[0] for line in lines if script in line and 'line ' in line]
    (folder/'run.json').write_text(json.dumps(row,ensure_ascii=False,indent=2)+'\n')
    print(name,p.returncode,row.get('error',''),flush=True)
    return row['returncode'] or row.get('incomplete',False)

failed=False
ran=0
for ui in ('tui','gui'):
    if args.only and args.only!=ui:continue
    if ui=='gui' and not args.has_gui:continue
    pairs=[(route,n) for route in (ui+'-mouse',ui+'-keys') if not args.route or route==args.route for n,ids in flows.items() if not args.scenario or args.scenario in ids]
    if ui=='gui':pairs=[pair for pair in pairs if pair[1] in (1,6,7,8,9,10,14,15,91,92,93,51,52) or (args.package_sha and pair[1] in (*range(70,80),3,11,12,13,53,54,101,102,111,131,141,142,151,161,201,202,301,302,303))]
    else:pairs=[pair for pair in pairs if pair[1] not in (11,13,51,52,53,54)]
    if args.package_sha:
        for route in {route for route,_ in pairs}:
            selected=[n for r,n in pairs if r==route]
            plan={}
            for index in ([args.scenario] if args.scenario else range(1,17)):
                jobs=[dict(flow=n,driver=driver(route,n)[0]) for n in selected if index in flows[n]]
                plan[str(index)]=jobs
                if not jobs or any(not (scripts/j['driver']).is_file() for j in jobs):
                    print(f'{route}/{index:02}: 缺少执行器',file=sys.stderr);failed=True
            (out/f'{route}-plan.json').write_text(json.dumps(plan,indent=2))
    ran+=len(pairs)
    with ThreadPoolExecutor(1 if ui=='gui' else 4) as pool:
        failed|=any(list(pool.map(run,pairs)))
if not ran:sys.exit(2)
if failed:sys.exit(1)
