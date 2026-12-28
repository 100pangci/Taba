"""根据发行程序摘要和每次独立操作生成验收表，缺证返回非零。"""
import hashlib
import json
import re
import sys
from pathlib import Path
from collections import Counter

root=Path(sys.argv[1])
repo=Path(__file__).resolve().parents[1]
requirements='''启动 上下级 历史 刷新 目录选择 新建 取消恢复
逐项 范围 全选 反选 清空 排序 列宽 滚动 上下文菜单 混合切换
Drivers/x64选择 仅CAT和INF且哈希一致 逐级返回
十万条目 排序 查找 过滤 预览 定位 选择 提取 延迟 内存
ZIP创建 7z创建 测试 信息 读回 字典 加密 分卷 重名
自动 指定 复检 恢复 缺失 缺失时读取 表单保留 请求一致
普通RAR 双文件读回 跨目录 六档 固实 恢复记录 数据加密 文件名加密 分卷 错密重试
RAR中间卷浏览 测试 查找 部分提取 整包提取 缺卷 错密 损坏 补卷
扫描 递归 四布局切换 逐项排除 单包目录交付 保留相对目录交付 合并交付 原目录交付
混合批次 跳过 单项取消 补密 确认替换 仅失败重试 成功项不变
跳过 改名 覆盖 同类应用 取消 外部替换撤销授权
ZIP两次取消和确认 7z两次取消和确认 RAR保护
前台创建 测试 解压 暂停 继续 取消 退出返回 停工采样 交付清单
后台创建 测试 批量解压 新进程接管 控制 同ID
等待口令 等待冲突 重接 详情 子项取消 重试 清历史
设置 预设保存 删除 帮助 错误详情 焦点 退出 重启 终端恢复'''.splitlines()
flows={1:[1],2:[3],3:[1],4:[3],5:[2,4,51,52],6:[6],7:[7],8:[],9:[9,91,92,93],10:[],11:[4],12:[4],13:[4],14:[],15:[],16:[6]}
assert len(requirements)==len(flows)==16
commands=re.findall(r'^\| `([A-Za-z0-9_]+)` \|', (repo/'docs/parity.md').read_text(),re.M)
assert commands and len(commands)==len(set(commands))
rows=[]
summary={}
read=lambda p:json.loads(p.read_text())
for package in ['full','terminal']:
    manifest=root/f'{package}-files.json'
    if not manifest.exists():continue
    release=read(manifest)
    with (repo/'dist'/release['package']).open('rb') as archive:
        assert hashlib.file_digest(archive,'sha256').hexdigest()==release['sha256']
    for route in (['gui-mouse','gui-keys'] if package=='full' else [])+['tui-mouse','tui-keys']:
        gui=route.startswith('gui')
        elf=release['files']['taba-desktop' if gui else 'taba']
        column=f'{package}/{route}'
        counts=Counter()
        for n,description in enumerate(requirements,1):
            expected=description.split()
            assertions=dict.fromkeys(expected,'未测试')
            runs=[]
            for f in flows[n]:
                if gui and (f not in (1,6,7,9,91,92,93,51,52) or n==1):continue
                p=root/package/f'{route}-{f}'/'run.json'
                if not p.exists():continue
                run=read(p)
                assert run['elf']==elf and run['route']==route and run['flow']==f
                result=run.get('result',{})
                checks=result.get('checks',{})
                if isinstance(checks,list):checks=dict.fromkeys(checks,True)
                failed=bool(run['returncode']) or result.get('elf')!=elf or not any(q.stat().st_size for q in p.parent.iterdir() if q!=p)
                active,other=('mouse','keys') if route.endswith('mouse') else ('keys','mouse')
                failed|=result.get(active,0)<=0 or result.get(other)!=0 or result.get('text',-1)<0
                runs.append(dict(evidence=str(p.relative_to(root)),seconds=run['seconds'],actions={k:result.get(k) for k in ('keys','mouse','text')},actual=result,error=run.get('error'),failed=failed))
                if failed and not checks:continue
                def mark(*ids):
                    for i in ids:assertions[expected[i]]='通过'
                if n==2:
                    if checks.get('anchor_range_extract'):mark(1)
                    if checks.get('filter_all_hidden_not_written'):mark(2)
                    if checks.get('invert_and_clear'):mark(3,4)
                    if checks.get('sort_and_scroll'):mark(5,7)
                if n==4:
                    if checks.get('sort_and_scroll'):mark(0,1)
                    if checks.get('recursive_find'):mark(2)
                    if checks.get('filter_all_hidden_not_written'):mark(3)
                    if checks.get('preview_and_locate'):mark(4,5)
                    if checks.get('locate_single_extract'):mark(6,7)
                if n==5 and checks.get('encrypted_split_volumes'):mark(6,7)
                if n==11 and checks.get('conflict_rename'):mark(1)
                if n==11 and checks.get('conflict_skip_and_cancel'):mark(0,4)
                if n==13 and checks.get('cancel_create_clean'):mark(0,5)
                if n==13 and checks.get('pause_bytes_stable') and checks.get('encrypted_split_volumes'):mark(3,4)
                if n==3:
                    for i,key in enumerate(('extract_selected','content_match','return_to_archive')):
                        if checks.get(key) is True:mark(i)
                if n==1 and checks.get('address_history'):mark(0,1,2)
                if n==5 and checks.get('zip_create'):mark(0)
                if n==5 and checks.get('7z_create'):mark(1)
                if n==5 and f==2 and all(checks.get(k) for k in ('zip_create','7z_create','zip_ui_test_info_open','7z_ui_test_info_open','zip_ui_extract_tree','7z_ui_extract_tree','duplicate_rejected')):mark(0,1,2,3,4,8)
                if n==6 and (gui or all(checks.get(k) for k in ('explicit','missing','reset'))):mark(0,1,2,3,4)
                if n==7 and (result.get('created') or checks.get('readback')):mark(0,1)
                if n==9 and all(checks.get(k) for k in ('scan','recursive','exclude','two_outputs')):
                    mark(0,1,3)
                    if f==9 and checks.get('four_layouts'):mark(2)
                    if checks.get('layout_'+str(4 if f==9 else f-90)):mark(4 if f==9 else f-86)
                if n==16:
                    mark(0,6)
                    if not gui:mark(3)
            missing=[k for k,v in assertions.items() if v!='通过']
            status='未测试' if not runs else '失败' if any(x['failed'] for x in runs) else '部分通过' if missing or any(x['actual'].get('missing') for x in runs) else '通过'
            counts[status]+=1
            history=[str(p.relative_to(root)) for f in flows[n] for p in root.glob(f'initial*/{package}/{route}-{f}/run.json')]
            rows.append(dict(previous=history,column=column,id=n,host='Xwayland/XTest' if gui else 'Linux PTY',package_sha256=release['sha256'],elf_sha256=elf,status=status,assertions=assertions,missing=missing,runs=runs))
        summary[column]=dict(counts)
assert rows and len(rows)==16*len(summary)
assert len({(r['column'],r['id']) for r in rows})==len(rows)
for row in rows:
    if row['status']=='通过':
        assert row['runs'] and not row['missing']
        assert all(not run['failed'] and run['seconds']>0 for run in row['runs'])

appendix={cmd:dict.fromkeys(summary,'未测试') for cmd in commands}
(root/'matrix.json').write_text(json.dumps(dict(summary=summary,cells=rows,command_audit=appendix),ensure_ascii=False,indent=2)+'\n')
lines=['# 发行包交互复验','', '各列独立计数。复合流程的动作数与耗时见 [JSON](matrix.json)，共用流程不重复相加。失败表示该流程中断，无法据此判定每个关联功能都存在缺陷。未单独核验的命令保留未测试。','']
def table(name,entries):
    lines.extend(['|'+name+'|'+'|'.join(summary)+'|','|---|'+'---|'*len(summary)])
    for label,values in entries:lines.append('|'+label+'|'+'|'.join(values)+'|')
    lines.append('')
states=['通过','部分通过','失败','未测试','确实不适用']
table('统计',[(status,[str(summary[col].get(status,0)) for col in summary]) for status in states])
table('验收项',[(f'{i:02} {label}',[r['status'] for r in rows if r['id']==i]) for i,label in enumerate(requirements,1)])
table('共享命令独立复验',[(k,v.values()) for k,v in appendix.items()])
(root/'matrix.md').write_text('\n'.join(lines))
print(summary)
if len(rows)!=96 or any(r['status']!='通过' for r in rows) or any('未测试' in v.values() for v in appendix.values()):sys.exit(1)
