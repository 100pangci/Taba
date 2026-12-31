"""根据发行程序摘要和每次独立操作生成验收表，缺证返回非零。"""
import hashlib
import os
import json
import re
import sys
from pathlib import Path
from collections import Counter

if not __debug__:sys.exit('验收禁止使用 Python 优化模式')
strict='--phase26' in sys.argv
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
if strict:
    import tarfile,subprocess,math
    shared=re.findall(r'^    (\w+),\d,"',(repo/'crates/taba-classic/src/command.rs').read_text(),re.M)
    import runpy
    phase30=runpy.run_path(str(repo/'scripts/routes30.py'))
    if len(phase30['BASELINE'])!=36 or len(shared)!=43 or set(shared)!=phase30['REQUIRED'] or set(shared)!=set(commands):sys.exit('命令定义不同 '+str(set(shared)^set(commands)))
    requirements[8]+=' 重复来源去重 输出目录不重扫'
    flows.update({1:[1,101,102],2:[3,201,202],5:[2,4,51,52,53,54],7:[7,*range(70,80)],8:[8,302,303],10:[10],11:[4,11,111],12:[4,12,301],13:[4,13,131],14:[14,141,142],15:[15,151],16:[6,161]})
rows=[]
summary={}
links={}
supplement={}
def mixed_evidence(package,gui,elf,digest,root):
    folder=root/'mixed'/package/('gui' if gui else 'tui')
    record=folder/'run.json'
    index=root/'mixed/mixed.json'
    if not record.is_file() or not index.is_file():return False
    run=read(record)
    data=run.get('result',{})
    if run.get('label')!=f'{package}-{"gui" if gui else "tui"}-mixed' or read(index).count(run)!=1:return False
    if run.get('exit')!=0 or run.get('package_sha256')!=digest or run.get('elf')!=elf or data.get('elf')!=elf:return False
    if any(type(data.get(key))!=int or data[key]<=0 for key in ('mouse','keys')):return False
    if data.get('checks',{}).get('content_match') is not True:return False
    for key in ('marked','extract','result','return'):
        image=folder/('mixed-'+key+('.png' if gui else '.txt'))
        if image.is_symlink() or not image.is_file() or not image.stat().st_size:return False
        if gui and subprocess.run(['magick','identify','-quiet',image],capture_output=True).returncode:return False
        if not gui and not image.read_text().strip():return False
    return True

def settings_request(screen,gui):
    # 从提取和建包两张实际表单读取字段，各列都按同一份夹具核对。
    fields=[('read-target','160x24+166+265','输出record.txt'),
            ('read-target','140x24+280+322','当前目录全部'),
            ('read-target','120x24+280+354','逐项询问'),
            ('after-error','180x24+167+133','1个来源verify'),
            ('after-error','140x24+280+252','verify.rar'),
            ('after-error','140x24+280+314','RAR'),
            ('after-error','140x24+280+346','标准')]
    for stage,crop,expected in fields:
        path=screen(stage)
        if not path.is_file() or path.is_symlink():return False
        if gui:
            pixels=subprocess.check_output(['magick',path,'-crop',crop,'+repage','-resize','300%','png:-'],timeout=8)
            actual=subprocess.check_output(['tesseract','stdin','stdout','-l','chi_sim+eng','--psm','7'],input=pixels,timeout=10).decode()
            if ''.join(actual.split())!=expected:return False
        else:
            token={'RAR':'压缩格式‹RAR›','标准':'压缩等级‹标准›','verify.rar':'文件名verify.rar',
                   '当前目录全部':'提取范围‹当前目录全部›','逐项询问':'同名处理‹逐项询问›'}.get(expected,expected)
            if token not in ''.join(path.read_text().split()):return False
    return True

def evidence_ok(folder,gui,route,flow):
    if flow==1:
        prefix=('mouse' if route.endswith('mouse') else 'keyboard') if gui else route+'-s1'
        selection='marked' if route=='tui-mouse' else 'folder'
        for stage in ('main',selection,'extract','result','return'):
            q=folder/(prefix+'-'+stage+('.png' if gui else '.txt'))
            if not q.is_file() or q.is_symlink():return False
    if gui:
        images=list(folder.glob('*.png'))
        return bool(images) and all(q.stat().st_size>0 and subprocess.run(['magick','identify','-quiet',q],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode==0 for q in images)
    screens=list(folder.glob('*.txt'))
    return bool(screens) and all(q.read_text().strip() for q in screens)

read=lambda p:json.loads(p.read_text())
kind=sys.argv[sys.argv.index('--package')+1] if '--package' in sys.argv else 'full'
if kind not in ('full','terminal'):sys.exit('未知验收包')
routes=('gui-mouse','gui-keys','tui-mouse','tui-keys') if kind=='full' else ('tui-mouse','tui-keys')
for package in [kind]:
    manifest=root/f'{package}-files.json'
    if not manifest.exists():
        if strict:print(package,'01-16 缺少发行清单',file=sys.stderr)
        continue
    release=read(manifest)
    if strict:
        name=subprocess.check_output([sys.executable,'-I',repo/'scripts/distribution.py','--stem',package],text=True).strip()
        if release['package']!=name+'.tar.gz':sys.exit(package+'/01-16 错误包')
        with tarfile.open(Path(os.environ.get('TABA_DIST_DIR',repo/'dist'))/release['package']) as tf:
            for entry in ['taba']:
                if hashlib.file_digest(tf.extractfile(name+'/'+entry),'sha256').hexdigest()!=release['files'].get(entry):sys.exit(package+'/01-16 程序摘要不符')
    with (Path(os.environ.get('TABA_DIST_DIR',repo/'dist'))/release['package']).open('rb') as archive:
        if hashlib.file_digest(archive,'sha256').hexdigest()!=release['sha256']:sys.exit(package+'/01-16 归档摘要不符')
    for route in routes:
        gui=route.startswith('gui')
        elf=release['files']['taba']
        launch='gui' if gui else 'tui'
        column=f'{package}/{route}'
        counts=Counter()
        if strict:supplement[column]={str(f):False for f in phase30['SUPPLEMENT']}
        for n,description in enumerate(requirements,1):
            expected=description.split()
            assertions=dict.fromkeys(expected,'未测试')
            runs=[]
            verified_formats=set()
            verified_levels=set()
            # 复测以整格为单位选用同一批次，禁止从旧流程补缺失断言。
            batches={9:'grouped',12:'delete'}
            if gui:batches.update({2:'desktop04',4:'desktop04',5:'desktop05',15:'desktop15'})
            batch=root
            if strict and (root/f'{n:02}-all'/package/f'{route}-plan.json').is_file():
                candidate=root/f'{n:02}-all'
                plan=read(candidate/package/f'{route}-plan.json')
                if set(plan)!={str(n)} or not plan[str(n)]:sys.exit(f'{column}/{n:02} 非整格复验计划')
                if any(not (candidate/package/f"{route}-{entry['flow']}"/'run.json').is_file() for entry in plan[str(n)]):sys.exit(f'{column}/{n:02} 复验缺流程')
                batches[n]=candidate.name
            if strict and (root/f'{n:02}-{route}'/package/f'{route}-plan.json').is_file():
                batches[n]=f'{n:02}-{route}'
            if strict and n in batches:
                candidate=root/batches[n]
                if (candidate/package/f'{route}-plan.json').is_file():
                    if read(candidate/f'{package}-files.json')!=release:sys.exit(f'{column}/{n:02} 复测包清单不同')
                    batch=candidate
            if strict and not gui and n in (2,4) and (root/'loading'/package/f'{route}-3/run.json').exists():batch=root/'loading'
            # 同一个流程可能服务多个场景。单项复验只给计划内的场景计分。
            route_plan=batch/package/f'{route}-plan.json'
            scheduled=read(route_plan).get(str(n),[]) if strict and route_plan.is_file() else None
            for f in flows[n]:
                if scheduled is not None and not any(entry['flow']==f for entry in scheduled):continue
                if not strict and gui and (f not in (1,6,7,9,91,92,93,51,52) or n==1):continue
                p=batch/package/f'{route}-{f}'/'run.json'
                if not p.exists():continue
                try:run=read(p)
                except (ValueError,OSError):sys.exit(f'{column}/{n:02} 记录损坏')
                if not isinstance(run,dict):sys.exit(f'{column}/{n:02} 记录类型错误')
                if (run.get('elf'),run.get('route'),run.get('flow'))!=(elf,route,f):sys.exit(f'{column}/{n:02} 程序或路线不符')
                # 桌面与终端共用同一个 taba，用启动方式区分两路证据。
                if run.get('launch',launch)!=launch:sys.exit(f'{column}/{n:02} 启动方式不符')
                result=run.get('result',{})
                checks=result.get('checks',{})
                if isinstance(checks,list):checks=dict.fromkeys(checks,True)
                if not isinstance(checks,dict):sys.exit(f'{column}/{n:02} 断言类型错误')
                if strict and any(type(v) is not bool for v in checks.values()):sys.exit(f'{column}/{n:02} 非布尔断言')
                failed=run.get('returncode')!=0 or result.get('elf')!=elf or not any(q.stat().st_size for q in p.parent.iterdir() if q!=p)
                active,other=('mouse','keys') if route.endswith('mouse') else ('keys','mouse')
                failed |= any(type(result.get(k)) is not int or result[k]<0 for k in ('mouse','keys','text')) or result[active]==0 or result[other]!=0
                if strict:
                    failed |= type(run.get('returncode')) is not int or type(run.get('seconds')) not in (float,int) or not math.isfinite(run['seconds']) or run['seconds']<=0
                    failed |= run.get('package_sha256')!=release['sha256'] or not checks or not evidence_ok(p.parent,gui,route,f)
                    if not failed and f in phase30['SUPPLEMENT']:
                        ok=phase30['audit'](p.parent,gui,route.endswith('mouse'),f,checks)
                        supplement[column][str(f)]=ok
                        failed |= not ok
                        if ok:
                            for cmd in (phase30['COMMANDS'] if f==301 else ['Salvage'] if f==302 else []):
                                links.setdefault(cmd,{})[column]=dict(check=cmd,evidence=str(p.relative_to(root)),scenario=n)
                    if failed:print(f'{column}/{n:02} 子流程 {f} 失败或缺少证据',file=sys.stderr)
                runs.append(dict(evidence=str(p.relative_to(root)),seconds=run['seconds'],actions={k:result.get(k) for k in ('keys','mouse','text')},actual=result,error=run.get('error'),failed=failed))
                if failed and (strict or not checks):continue
                if strict:
                    for command,check in [('Delete','zip_delete_both'),('Extract','content_match'),('Add','zip_create'),('Test','zip_ui_test_info_open'),('Info','7z_ui_test_info_open'),('Find','recursive_find'),('Filter','filter_all_hidden_not_written'),('Filter','current_filter'),('Locate','locate_single_extract'),('Settings','reset'),('History','address_history'),('Preview','preview_and_locate'),('Tasks','same_job'),('Range','anchor_range_extract')]:
                        if check=='zip_delete_both' and not (checks.get('7z_delete_both') and checks.get('rar_delete_disabled')):continue
                        if gui and check=='zip_delete_both' and (p.parent/'events.txt').read_text().splitlines().count('TABA_UI command Delete')!=6:continue
                        if checks.get(check) is True:
                            links.setdefault(command,{})[column]=dict(check=check,evidence=str(p.relative_to(root)),scenario=n)
                def mark(*ids):
                    for i in ids:assertions[expected[i]]='通过'
                if n==2 and checks.get('marked_one'):mark(0)
                if n==4 and checks.get('large_open') and checks.get('single_extract') and checks.get('timing') and checks.get('memory'):
                    size=read(p.parent/'scale.json')
                    if size['entries']==100000 and size['seconds']>0 and size['peak_kib']>0:mark(0,6,7,8,9)
                if strict and n==11 and f==111:
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    def conflict_stage(stage):
                        prefix=mode if gui else 'engine-'+mode
                        names=['request','conflict','result']+(['all'] if stage in ('rename','overwrite') else [])
                        return all((p.parent/(prefix+'-'+stage+'-'+k+('.png' if gui else '.txt'))).is_file() for k in names)
                    if checks.get('cancel_preserved') and conflict_stage('cancel'):mark(4)
                    if checks.get('replacement_rejected') and conflict_stage('replace'):mark(5)
                    if checks.get('rename_pair') and conflict_stage('rename'):mark(1)
                    if checks.get('overwrite_pair') and conflict_stage('overwrite'):mark(2,3)
                if n==11 and checks.get('skip_preserved'):mark(0)
                if strict and n==12 and f==12 and gui:
                    prefix='mouse' if route.endswith('mouse') else 'keyboard'
                    def captured(stage):return (p.parent/(prefix+'-'+stage+'.png')).is_file()
                    for i,fmt in enumerate(('zip','7z')):
                        if checks.get(fmt+'_delete_both') and all(captured(fmt+'-'+stage) for stage in ('marked','first1','cancel1','second2','cancel2','second3','deleted','kept')):mark(i)
                    if checks.get('rar_delete_disabled') and captured('rar-marked') and captured('rar-protected'):mark(2)
                if strict and n==12 and f==12 and not gui:
                    prefix='engine-'+('mouse' if route.endswith('mouse') else 'keyboard')+'-'
                    def screen(stage):
                        file=p.parent/(prefix+stage+'.txt')
                        return file.read_text() if file.is_file() else ''
                    for i,fmt in enumerate(('zip','7z')):
                        if (checks.get(fmt+'_delete_both') and all('drop.txt' in screen(fmt+'-cancel'+level) for level in '12')
                            and '再次确认删除' in screen(fmt+'-second') and '删除 · 完成' in screen(fmt+'-deleted')
                            and 'keep.txt' in screen(fmt+'-kept') and 'drop.txt' not in screen(fmt+'-kept')):mark(i)
                    if checks.get('rar_delete_disabled') and '·删除·' in screen('rar-protected'):mark(2)
                if strict and n==13 and f==131:
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    prefix=mode if gui else 'engine-'+mode
                    def front_stage(stage):
                        path=p.parent/(prefix+'-'+stage+('.png' if gui else '.txt'))
                        return path.is_file() and not path.is_symlink() and path.stat().st_size>0
                    record=p.parent/'foreground.json'
                    data=read(record) if record.is_file() and not record.is_symlink() else {}
                    files=data.get('files',{})
                    samples=data.get('samples',{})
                    if checks.get('front_create') and all(map(front_stage,('resume-create','resume-running','resume-result'))):mark(0)
                    if checks.get('front_test') and all(map(front_stage,('test','tested'))):mark(1)
                    if checks.get('front_extract') and all(map(front_stage,('extract','extracted'))):mark(2)
                    if checks.get('front_pause') and all(map(front_stage,('cancel-paused','resume-paused'))):mark(3)
                    if checks.get('front_resume') and all(map(front_stage,('resume-paused','resume-result'))):mark(4)
                    if checks.get('front_cancel') and all(map(front_stage,('cancel-running','cancel-paused','cancel-result'))):mark(5)
                    if checks.get('front_return') and all(map(front_stage,('cancel-return','resume-return','return'))):mark(6)
                    if checks.get('front_stopped') and set(samples)=={'cancel','resume'} and all(
                            len(series)==5 and all(row==series[0] and len(row)==2 and all(type(x)==int and x>=0 for x in row) and row[1]>0 for row in series)
                            for series in samples.values()):mark(7)
                    if checks.get('front_delivery') and set(files)=={'payload.bin','payload.zip','payload/payload.bin'} and all(
                            re.fullmatch('[0-9a-f]{64}',v) for v in files.values()) and files['payload.bin']==files['payload/payload.bin']!=files['payload.zip']:mark(8)
                if not strict and n==13 and checks.get('foreground_test'):mark(1)
                if strict and n==2 and f==202:
                    hashes=read(p.parent/'repair.json')
                    prefix=('mouse' if route.endswith('mouse') else 'keyboard')
                    if not gui:prefix='engine-'+prefix
                    if (checks.get('repair_verified') and checks.get('source_unchanged')
                            and hashes['repaired']==hashes['original']!=hashes['source']
                            and all(re.fullmatch('[0-9a-f]{64}',h) for h in hashes.values())
                            and all((p.parent/(prefix+'-'+stage+('.png' if gui else '.txt'))).is_file() for stage in ('repair','result'))
                            and (not gui or 'TABA_UI command Repair' in (p.parent/'events.txt').read_text().splitlines())):
                        links.setdefault('Repair',{})[column]=dict(check='repair_verified',evidence=str(p.relative_to(root)),scenario=n)
                if strict and n==2 and f==201:
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    def selection_stage(stage):
                        name=f'{mode}-{stage}.png' if gui else f'engine-{mode}-{stage}.txt'
                        return (p.parent/name).is_file() and not (p.parent/name).is_symlink()
                    def selection_commands(*cmds):
                        for cmd in cmds:links.setdefault(cmd,{})[column]=dict(check='selection_counts' if cmd in ('Range','All','Clear','Invert','Anchor') else 'context_toggle' if cmd in ('Actions','Select') else 'column_width',evidence=str(p.relative_to(root)),scenario=n)
                    if checks.get('context_toggle') and all(selection_stage(k) for k in ('one','context','selection-submenu','toggled')):
                        mark(0,8);selection_commands('Actions','Select')
                    if checks.get('column_width') and checks.get('layout_reset') and all(selection_stage(k) for k in ('layout','width','resized','reset')):
                        mark(6);selection_commands('Layout','Reset')
                    expected_selection={'one':1,'toggled':0,'range':3,'inverted':1,'all':4,'clear':0}
                    if gui:
                        proof=p.parent/'selection.json'
                        observed_selection=json.loads(proof.read_bytes()) if proof.is_file() and not proof.is_symlink() else {}
                        verified=all(observed_selection.get(stage)==count for stage,count in expected_selection.items())
                    else:
                        verified=all(selection_stage(stage) and f'已选 {count} 项' in
                            (p.parent/f'engine-{mode}-{stage}.txt').read_text() for stage,count in expected_selection.items())
                    if checks.get('selection_counts') and all(selection_stage(k) for k in expected_selection) and verified:
                        mark(1,2,3,4);selection_commands('Anchor','Range','Invert','All','Clear')
                if n==2:
                    if strict and mixed_evidence(package,gui,elf,release['sha256'],batch):mark(9)
                    if checks.get('anchor_range_extract'):mark(1)
                    if checks.get('filter_all_hidden_not_written'):mark(2)
                    if checks.get('invert_and_clear'):mark(3,4)
                    if checks.get('sort_and_scroll'):mark(5,7)
                if n==4:
                    if strict and gui:
                        if (p.parent/'observed.json').is_file():
                            seen=read(p.parent/'observed.json')
                            commands_seen=[line.split()[-1] for line in (p.parent/'events.txt').read_text().splitlines() if line.startswith('TABA_UI command ')]
                            prefix='mouse' if route.endswith('mouse') else 'keyboard'
                            def shown(stage):return (p.parent/f'{prefix}-{stage}.png').is_file()
                            if checks.get('sort_and_scroll') and shown('sorted') and shown('scrolled') and seen.get('sorted-218')=='item099997.txt' and seen.get('sorted-242')=='item099996.txt' and seen.get('scrolled-170')!=seen.get('sorted-218') and re.fullmatch(r'item0999[0-9]{2}\.txt',seen.get('scrolled-170','')):mark(1)
                            if checks.get('recursive_find') and 'Find' in commands_seen and shown('found') and seen.get('found-194')=='nested/needle.txt':mark(2)
                            if checks.get('current_filter') and 'Filter' in commands_seen and shown('filtered') and seen.get('filtered-194')=='needle.txt' and seen.get('only_output')=='needle.txt' and seen.get('sha256')==hashlib.sha256(b'PREVIEW TARGET 24680').hexdigest():mark(3)
                            if checks.get('preview_and_locate') and 'Preview' in commands_seen and shown('preview') and seen.get('preview')=='PREVIEWTARGET24680':mark(4)
                            if checks.get('preview_and_locate') and 'Locate' in commands_seen and shown('located') and seen.get('located-194')=='sibling.txt' and seen.get('located-218')=='needle.txt':mark(5)
                        continue
                    if checks.get('sort_and_scroll'):
                        if strict:
                            sorted_text=(p.parent/f'{route}-s3-sorted.txt').read_text()
                            scrolled=(p.parent/f'{route}-s3-scrolled.txt').read_text()
                            if '名称 ↓' in sorted_text and '文書 099998.txt' in sorted_text and '文書 099997.txt' in sorted_text and sorted_text.index('099998.txt')<sorted_text.index('099997.txt') and sorted_text.splitlines()[5]!=scrolled.splitlines()[5]:mark(0,1)
                        else:mark(0,1)
                    if checks.get('memory') and checks.get('timing'):
                        metrics=read(p.parent/'scale.json')
                        if metrics['entries']==100000 and metrics['seconds']>0 and metrics['peak_kib']>0 and checks.get('saw_loading_indicator') and metrics.get('loading') is not None and 0<=metrics['loading']<metrics['seconds']:mark(8,9)
                    if checks.get('recursive_find'):mark(2)
                    if checks.get('filter_all_hidden_not_written'):mark(3)
                    if checks.get('preview_and_locate'):mark(4,5)
                    if checks.get('locate_single_extract'):mark(6,7)
                if strict and gui and n==5:
                    prefix='mouse' if route.endswith('mouse') else 'keyboard'
                    def images(*stages):return all((p.parent/f'{prefix}-{stage}.png').is_file() for stage in stages)
                    if f==53 and checks.get('dictionary_verified') and images('configured','created','locked','retry','unlocked'):
                        import random
                        v=read(p.parent/'volumes.json')
                        if len(v['lengths'])==2 and v['lengths'][0]==10485760 and v['lengths'][1]>0 and v['sha256']==hashlib.sha256(random.Random(2605).randbytes(11*1024*1024)).hexdigest():mark(5)
                    if f==54 and checks.get('duplicate_rejected') and checks.get('rename_after_conflict') and images('existing','rejected','rename','renamed'):mark(8)
                    if f in (51,52) and images('info','tested','result'):
                        events=(p.parent/'events.txt').read_text().splitlines()
                        fmt='zip' if f==51 else '7z'
                        if checks.get(fmt+'_ui_test_info_open') and all('TABA_UI command '+cmd in events for cmd in ('Test','Info')):verified_formats.add(fmt)
                if n==5 and checks.get('encrypted_split_volumes'):
                    if strict:
                        if checks.get('header_encrypted_and_content') and checks.get('wrong_password_retry'):mark(6,7)
                        if not gui:
                            advanced=p.parent/f'{route}-s4-advanced.txt'
                            result_screen=p.parent/f'{route}-s4-added.txt'
                            if advanced.exists() and result_screen.exists() and re.search(r'字典上限\s+‹ 1 MiB ›',advanced.read_text()) and '实际方法 LZMA2:20 7zAES:19，字典上限 1.0 MiB' in result_screen.read_text():mark(5)
                    else:mark(6,7)
                if n==11 and checks.get('conflict_rename'):mark(1)
                if n==11 and checks.get('conflict_skip_and_cancel'):mark(0,4)
                if not strict and n==13 and checks.get('cancel_create_clean'):mark(0,5)
                if not strict and n==13 and checks.get('pause_bytes_stable') and checks.get('encrypted_split_volumes'):mark(3,4)
                if strict and n==3 and checks.get('content_match') and checks.get('return_to_archive'):
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    if gui:
                        def visible(stage,crop):
                            path=p.parent/f'{mode}-{stage}.png'
                            pixels=subprocess.check_output(['magick',path,'-crop',crop,'+repage','-channel','R','-separate','-resize','300%','-contrast-stretch','1%x1%','png:-'],timeout=8)
                            return ''.join(subprocess.check_output(['tesseract','stdin','stdout','-l','chi_sim+eng','--psm','7'],input=pixels,timeout=10).decode().split())
                        entered=r'Drivers\x64' in visible('folder','285x22+300+104')
                        returned=visible('return','100x22+583+207')==str((repo/'crates/taba-core/tests/data/打印机驱动.zip').stat().st_size)+'B'
                    else:
                        stage='marked' if mode=='mouse' else 'folder'
                        entered=r'Drivers\x64' in (p.parent/f'{route}-s1-{stage}.txt').read_text()
                        returned=any(line.startswith('>') and '打印机驱动.zip' in line for line in (p.parent/f'{route}-s1-return.txt').read_text().splitlines())
                    if entered and returned:
                        for cmd in ('Enter','Up'):
                            links.setdefault(cmd,{})[column]=dict(check='return_to_archive',evidence=str(p.relative_to(root)),scenario=n)
                if strict and n==16 and checks.get('reset') and checks.get('form_retained'):
                    if not gui or 'TABA_UI command Exit' in (p.parent/'events.txt').read_text().splitlines():
                        links.setdefault('Exit',{})[column]=dict(check='reset',evidence=str(p.relative_to(root)),scenario=n)
                    if not gui and any('帮助' in t.read_text() for t in p.parent.glob('engine-*-help.txt')):
                        links.setdefault('Help',{})[column]=dict(check='help',evidence=str(p.relative_to(root)),scenario=n)
                if n==3:
                    for i,key in enumerate(('extract_selected','content_match','return_to_archive')):
                        if checks.get(key) is True:mark(i)
                if strict and n==1 and f==102 and checks.get('navigation_commands'):
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    def nav_screen(stage):
                        path=p.parent/(f'{mode}-{stage}.png' if gui else f'engine-{mode}-{stage}.txt')
                        if path.is_file() and not path.is_symlink() and path.stat().st_size:
                            return 'image' if gui else path.read_text()
                        return ''
                    events=(p.parent/'events.txt').read_text().splitlines() if gui else []
                    for cmd,stage,token in [('Open','opened','needle.txt'),('Back','back','outside.txt'),('Next','next','needle.txt'),
                            ('Address','address','清空'),('Unfilter','unfiltered','other.txt'),('About','about','随包 7-Zip'),('Mouse','mouse-off','鼠标已关闭')]:
                        screen=nav_screen(stage)
                        if not screen or (gui and f'TABA_UI command {cmd}' not in events) or (not gui and token not in screen):continue
                        if cmd=='Open' and not (nav_screen('open-dialog') and nav_screen('path')):continue
                        if cmd=='Unfilter' and not nav_screen('filtered'):continue
                        if cmd=='Mouse' and (not checks.get('mouse_capture') or (mode=='keyboard' and '鼠标已开启' not in nav_screen('mouse-on'))):continue
                        links.setdefault(cmd,{})[column]=dict(check=stage,evidence=str(p.relative_to(root)),scenario=n)
                    proof=p.parent/'appearance.json'
                    if proof.is_file() and not proof.is_symlink():
                        prefs=read(proof)
                        assert prefs['before']!=prefs['after'] and prefs['theme']=='dark'
                        assert prefs['language']=='en' and prefs['directory']=='inside'
                        for cmd,stage,token in [('CycleTheme','theme','other.txt'),('CycleLanguage','language','Commands')]:
                            screen=nav_screen(stage)
                            if not checks.get(stage) or not screen:continue
                            if gui and f'TABA_UI command {cmd}' not in events:continue
                            if not gui and token not in screen:continue
                            links.setdefault(cmd,{})[column]=dict(check=stage,evidence=str(p.relative_to(root)),appearance=str(proof.relative_to(root)),scenario=n)
                if strict and n==1 and f==101:
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    def picker_stage(stage):
                        path=p.parent/(f'{mode}-{stage}.png' if gui else f'engine-{mode}-{stage}.txt')
                        return path.is_file() and not path.is_symlink() and path.stat().st_size>0
                    if checks.get('refresh') and picker_stage('start') and picker_stage('refresh'):
                        mark(3)
                        links.setdefault('Refresh',{})[column]=dict(check='refresh',evidence=str(p.relative_to(root)),scenario=n)
                    if checks.get('picker_cancel') and all(picker_stage(k) for k in ('draft','picker-True','cancelled')):mark(6)
                    if checks.get('created_directory') and all(picker_stage(k) for k in ('picker-False','mkdir','chosen','destination','published')):mark(4,5)
                    if gui and checks.get('picker_history') and picker_stage('history') and picker_stage('revisited') and 'TABA_UI command History' in (p.parent/'events.txt').read_text().splitlines():
                        mark(2)
                        links.setdefault('History',{})[column]=dict(check='picker_history',evidence=str(p.relative_to(root)),scenario=n)
                if n==1 and checks.get('address_history'):mark(0,1,2)
                if n==1 and gui and checks.get('content_match') and checks.get('return_to_archive'):mark(0,1)
                if n==5 and checks.get('zip_create'):mark(0)
                if n==5 and checks.get('7z_create'):mark(1)
                if n==5 and f==2 and all(checks.get(k) for k in ('zip_create','7z_create','zip_ui_test_info_open','7z_ui_test_info_open','zip_ui_extract_tree','7z_ui_extract_tree','duplicate_rejected')) and (not strict or checks.get('rename_after_conflict')):mark(0,1,2,3,4,8)
                if n==6 and ((gui and not strict) or all(checks.get(k) for k in ('explicit','missing','reset'))):
                    if strict:
                        mode='mouse' if route.endswith('mouse') else 'keyboard'
                        def screen(stage):
                            return p.parent/(f'{mode}-{stage}.png' if gui else f'engine-{mode}-{stage}.txt')
                        if screen('explicit').is_file():mark(1)
                        if screen('reset').is_file():mark(3)
                        if all(screen(k).is_file() for k in ('auto','missing','reset')):
                            if gui and checks.get('automatic'):mark(0,4)
                            if not gui and 'RAR 引擎可用' in screen('auto').read_text() and 'RAR 引擎不可用' in screen('missing').read_text() and 'RAR 引擎可用' in screen('reset').read_text():mark(0,4)
                        if checks.get('rechecked') and screen('recheck').is_file():mark(2)
                        if checks.get('read_disabled') and all(screen(k).is_file() for k in ('read-disabled','read-target','read-result')):mark(5)
                        if checks.get('form_retained') and all(screen(k).is_file() for k in ('retained','refused','error-details','after-error')):
                            mark(6)
                            if checks.get('read_disabled') and settings_request(screen,gui):mark(7)
                    else:mark(0,1,2,3,4)
                if strict and n==7 and f in (76,77,78,79):
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    prefix=mode if gui else 'engine-'+mode
                    def rar_stage(stage):
                        path=p.parent/(prefix+'-'+stage+('.png' if gui else '.txt'))
                        return path.is_file() and not path.is_symlink() and path.stat().st_size>0
                    if f==79 and checks.get('two_directories') and all(map(rar_stage,('format','result'))):mark(2)
                    if f==76 and checks.get('solid') and checks.get('recovery') and all(map(rar_stage,('advanced','options','format','result'))):mark(4,5)
                    if f in (77,78) and checks.get('data_encrypted') and all(map(rar_stage,('advanced','options','configured','result','published'))):
                        if f==77:mark(6)
                        elif all(checks.get(k) for k in ('encrypted_names','rar_volumes','wrong_retry')) and all(map(rar_stage,('locked','retry','unlocked'))):mark(7,8,9)
                if strict and n==7 and f in range(70,76) and checks.get(f'level_{f-70}'):
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    prefix=mode if gui else 'engine-'+mode
                    if checks.get('rar_independent_readback' if gui else 'readback') and all(
                        (p.parent/(prefix+'-'+stage+('.png' if gui else '.txt'))).is_file() for stage in ('format','result')):
                        verified_levels.add(f-70)
                        if len(verified_levels)==6:mark(3)
                if n==7 and f==7:
                    if not strict and (checks.get('rar_independent_readback') or checks.get('readback') or result.get('created')):mark(0,1)
                    if strict:
                        mode='mouse' if route.endswith('mouse') else 'keyboard'
                        prefix=mode if gui else 'engine-'+mode
                        proof=p.parent/'readback.json'
                        if checks.get('rar_create' if gui else 'create') and all((p.parent/(prefix+'-'+stage+('.png' if gui else '.txt'))).is_file() for stage in ('format','result')):mark(0)
                        if checks.get('rar_independent_readback' if gui else 'readback') and proof.is_file() and not proof.is_symlink() and read(proof)=={
                                'a.txt':hashlib.sha256('中文 日本語'.encode()).hexdigest(),'b.txt':hashlib.sha256(b'taba').hexdigest()}:mark(1)
                if strict and n==8:
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    def volume_stage(stage):
                        path=p.parent/(f'{mode}-{stage}.png' if gui else f'engine-{mode}-{stage}.txt')
                        return path.is_file() and not path.is_symlink() and path.stat().st_size>0
                    for idx,check,stages in [(0,'middle_open',('middle',)),(4,'whole_extract',('extract','result') if gui else ('extracted',)),(1,'volume_test',('test','tested')),(2,'volume_search',('query','found')),(3,'volume_selection',('selection','partial')),
                            (5,'missing_volume',('missing-volume-request','missing-volume')),
                            (6,'wrong_volume_password',('locked','retry','unlocked')),
                            (7,'volume_corruption',('damaged-volume-request','damaged-volume')),
                            (8,'volume_restored',('missing-volume','restored-volume-request','restored-volume'))]:
                        if checks.get(check) and all(volume_stage(stage) for stage in stages):mark(idx)
                if n==10 and checks.get('mixed_preview'):
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    prefix=mode if gui else 'engine-'+mode
                    def mixed_stage(stage):
                        path=p.parent/(prefix+'-'+stage+('.png' if gui else '.txt'))
                        return path.is_file() and not path.is_symlink() and path.stat().st_size>0
                    import random
                    proof=p.parent/'mixed-batch.json'
                    if not proof.is_file() or proof.is_symlink():continue
                    facts=read(proof)
                    ids=facts.get('ids',[]);before=facts.get('before',[])
                    if facts.get('transitions')!=[['failed','password','completed','password','failed'],
                        ['failed','cancelled','completed','password','failed'],['failed','cancelled','completed','completed','failed']]:continue
                    if facts.get('attempts')!=[1,2] or facts.get('retry')!=['completed','completed'] or len(ids)!=3 or not ids[0]==ids[1]!=ids[2]:continue
                    if facts.get('excluded')!=[False,False] or len(before)!=4 or before!=facts.get('after') or before[3]!=hashlib.sha256(b'good').hexdigest():continue
                    if facts.get('fixed')!=hashlib.sha256(b'repaired').hexdigest() or facts.get('restored')!=hashlib.sha256(random.Random(26).randbytes(390000)).hexdigest():continue
                    if all(map(mixed_stage,('mixed','preview'))):mark(0)
                    for idx,check,stages in [(1,'excluded',('exclude','excluded','queue')),
                            (2,'cancel_child',('queue','cancelled')),(3,'answered',('password','answered')),
                            (4,'confirmed',('confirm','completed')),(5,'failed_only',('queue','completed')),
                            (6,'kept_good',('queue','completed'))]:
                        if checks.get(check) and all(map(mixed_stage,stages)):mark(idx)
                if n==14 and checks.get('same_job'):mark(1,3,5)
                if strict and n==14 and f in (141,142):
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    prefix=mode if gui else 'engine-'+mode
                    def background_stage(k):
                        path=p.parent/(prefix+'-'+k+('.png' if gui else '.txt'))
                        return path.is_file() and not path.is_symlink()
                    if all(background_stage(k) for k in ('submitted','reconnected','completed')):
                        if f==141 and checks.get('create_reconnected') and background_stage('create'):
                            mark(0)
                            if checks.get('resume_after_exit') and background_stage('paused') and background_stage('resumed'):mark(4)
                        if f==142 and checks.get('batch_reconnected') and background_stage('batch'):mark(2)
                if strict and n==15:
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    def saved(stage):
                        name=f'{mode}-{stage}.png' if gui else f'engine-{mode}-{stage}.txt'
                        return (p.parent/name).is_file()
                    if f==15 and checks.get('password_reconnect') and checks.get('password_completed') and saved('completed') and saved('reconnect' if gui else 'reconnected'):
                        mark(0,2)
                        if checks.get('child_details') and saved('details'):mark(3)
                    if f==151:
                        if checks.get('conflict_reconnect') and all(saved(k) for k in ('pending','reconnected','resolve')):mark(1)
                        if checks.get('child_cancel') and saved('cancelled'):mark(4)
                        if checks.get('child_retry') and saved('retried') and saved('delivered'):mark(5)
                        if checks.get('clear_preserved') and all(saved(k) for k in ('parent','clear','cleared')):mark(6)
                if n==9 and all(checks.get(k) for k in ('scan','recursive','exclude','two_outputs')):
                    mark(0,1,3)
                    if strict and f==92 and checks.get('volume_group_once') and checks.get('output_not_scanned'):
                        import random
                        group=read(p.parent/'group.json')
                        digest=hashlib.sha256(random.Random(2609).randbytes(300000)).hexdigest()
                        if len(set(group['volumes']))==3 and group['sha256']==digest:mark(8)
                        if group['output']=='packs/out' and re.fullmatch('[0-9a-f]{64}',group['sentinel']):mark(9)
                    if f==9 and checks.get('four_layouts'):mark(2)
                    if checks.get('layout_'+str(4 if f==9 else f-90)):mark(4 if f==9 else f-86)
                if strict and n==16 and f==161:
                    mode='mouse' if route.endswith('mouse') else 'keyboard'
                    def preset_stage(stage):
                        name=f'{mode}-{stage}.png' if gui else f'engine-{mode}-{stage}.txt'
                        file=p.parent/name
                        return file.is_file() and not file.is_symlink() and file.stat().st_size>0
                    if checks.get('preset_saved') and all(preset_stage(k) for k in ('empty','name','saved','selected')):mark(1)
                    if checks.get('preset_deleted') and preset_stage('remove') and preset_stage('deleted'):mark(2)
                    if checks.get('help') and preset_stage('help' if gui else 'preset-help'):
                        mark(3)
                        links.setdefault('Help',{})[column]=dict(check='help',evidence=str(p.relative_to(root)),scenario=n)
                    if checks.get('focus_restored') and preset_stage('restored'):mark(5)
                    if checks.get('restarted') and preset_stage('restart'):mark(7)
                    if checks.get('termios_restored') and preset_stage('restored'):mark(8)
                if n==16:
                    if not strict or checks.get('reset'):mark(0,6)
                    if strict and checks.get('form_retained') and all(any(p.parent.glob('*-'+stage+('.png' if gui else '.txt'))) for stage in ('error-details','after-error')):mark(4)
                    if not gui and (not strict or any(p.parent.glob('*-help.txt'))):mark(3)
            if strict and gui and n==5:
                readbacks=set()
                for item in runs:
                    if item['failed']:continue
                    check=item['actual'].get('checks')
                    if not isinstance(check,dict):continue
                    for fmt,flow in [('zip',51),('7z',52)]:
                        if item['evidence'].endswith(f'-{flow}/run.json') and check.get(fmt+'_independent_readback'):readbacks.add(fmt)
                if readbacks=={'zip','7z'}:assertions[expected[4]]='通过'
            if strict and gui and n==5 and verified_formats=={'zip','7z'}:
                for i in (2,3):assertions[expected[i]]='通过'
            missing=[k for k,v in assertions.items() if v!='通过']
            status='未测试' if not runs else '失败' if any(x['failed'] for x in runs) else '部分通过' if missing or any(x['actual'].get('missing') for x in runs) else '通过'
            counts[status]+=1
            history=[str(p.relative_to(root)) for f in flows[n] for p in root.glob(f'initial*/{package}/{route}-{f}/run.json')]
            if batch!=root:
                history.extend(str(q.relative_to(root)) for f in flows[n] if (q:=root/package/f'{route}-{f}'/'run.json').exists())
            host='Linux PTY'
            if gui:host='Xwayland/XTest（虚拟 KWin）' if (batch/'virtual-kwin').exists() else 'Xwayland/XTest'
            rows.append(dict(previous=history,column=column,id=n,host=host,launch=launch,package_sha256=release['sha256'],elf_sha256=elf,status=status,assertions=assertions,missing=missing,runs=runs))
        summary[column]=dict(counts)
assert rows and len(rows)==16*len(summary)
assert len({(r['column'],r['id']) for r in rows})==len(rows)
for row in rows:
    if row['status']=='通过':
        assert row['runs'] and not row['missing']
        assert all(not run['failed'] and run['seconds']>0 for run in row['runs'])

appendix={cmd:dict.fromkeys(summary,'未测试') for cmd in commands}
if strict:
    for command,items in links.items():
        for col in items:appendix[command][col]='通过'
    for col in summary:
        if '/gui-' in col:appendix['Mouse'][col]='确实不适用'
    for row in rows:
        if row['missing']:print(f"{row['column']}/{row['id']:02} 缺少 {'、'.join(row['missing'])}",file=sys.stderr)
(root/'matrix.json').write_text(json.dumps(dict(summary=summary,cells=rows,command_audit=appendix,command_evidence=links,supplement=supplement),ensure_ascii=False,indent=2)+'\n')
lines=['# 发行包交互复验','', '各列独立计数。复合流程的动作数与耗时见 [JSON](matrix.json)，共用流程不重复相加。失败表示该流程中断，无法据此判定每个关联功能都存在缺陷。未单独核验的命令保留未测试。','']
def table(name,entries):
    lines.extend(['|'+name+'|'+'|'.join(summary)+'|','|---|'+'---|'*len(summary)])
    for label,values in entries:lines.append('|'+label+'|'+'|'.join(values)+'|')
    lines.append('')
states=['通过','部分通过','失败','未测试','确实不适用']
table('统计',[(status,[str(summary[col].get(status,0)) for col in summary]) for status in states])
table('验收项',[(f'{i:02} {label}',[r['status'] for r in rows if r['id']==i]) for i,label in enumerate(requirements,1)])
if strict:
    table('3.0-C 新增专项',[(title,['通过' if supplement[col][str(flow)] else '缺证' for col in summary]) for flow,title in phase30['SUPPLEMENT'].items()])
table('共享命令独立复验',[(k,v.values()) for k,v in appendix.items()])
(root/'matrix.md').write_text('\n'.join(lines))
print(summary)
if strict and any(not all(group.values()) for group in supplement.values()):sys.exit(1)
if len(requirements)!=16 or len(rows)!=16*len(routes) or any(r['status']!='通过' for r in rows) or any('未测试' in v.values() for v in appendix.values()):sys.exit(1)
