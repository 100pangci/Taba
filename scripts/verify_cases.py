"""仅以隔离合成样本验证分卷、扫描与四种布局。"""
import hashlib, json, os, random, secrets, shutil, subprocess, sys, tempfile, zipfile
from pathlib import Path

exe = Path(sys.argv[1]).resolve(strict=True)
os.umask(0o077)
with tempfile.TemporaryDirectory(prefix='taba-cases-') as tmp:
    root = Path(tmp)
    (root/'run').mkdir()
    env = dict(os.environ, HOME=tmp, XDG_CONFIG_HOME=tmp+'/cfg', XDG_STATE_HOME=tmp+'/state', XDG_RUNTIME_DIR=tmp+'/run')
    results = {'elf': hashlib.sha256(exe.read_bytes()).hexdigest()}
    def check(label, *args, codes=(0,), secret=b''):
        p = subprocess.run([exe,*args,'--json'],env=env,cwd=root,input=secret,capture_output=True,timeout=45)
        if secret: assert secret.strip() not in p.stdout+p.stderr
        obj = json.loads(p.stdout)
        results[label] = [p.returncode,(obj.get('error') or {}).get('code')]
        assert p.returncode in codes,(label,results[label])
        return obj['data']
    noise = random.Random(17).randbytes(780000)
    (root/'blob').write_bytes(noise)
    for level in ['store','fastest','fast','normal','good','max']:
        check(level,'create',level+'.rar','blob','--level',level)
        check(level+'-read','test',level+'.rar')
    shutil.copyfile(root/'max.rar',root/'pseudo.part2.rar')
    check('pseudo','test','pseudo.part2.rar')
    check('volumes','create','group.rar','blob','--volume-size','240KiB')
    parts=sorted(root.glob('group.part*.rar'))
    assert len(parts)==4
    for n in (0,1,3):
        parts[n].rename(root/'away')
        check('missing-'+str(n+1),'test',parts[2],codes=(1,))
        (root/'away').rename(parts[n])
    for width in (1,2,3):
        for i,part in enumerate(parts,1):shutil.copyfile(part,root/f'w{width}.part{i:0{width}}.rar')
        check('width-'+str(width),'test',f'w{width}.part{2:0{width}}.rar')
    x=bytearray(parts[1].read_bytes());x[len(x)//2]^=1;parts[1].write_bytes(x)
    check('corrupt','extract',parts[0],'--dest','broken',codes=(1,4))
    assert not (root/'broken/blob').exists()
    check('protected','create','lock.rar','blob','--password-stdin','--encrypt-names',secret=secrets.token_hex(15).encode()+b'\n')
    check('wrong','test','lock.rar','--password-stdin',secret=secrets.token_hex(15).encode()+b'\n',codes=(1,))
    for layout in ['per-archive','beside','preserve','merge']:
        folder=root/layout/'input';(folder/'child').mkdir(parents=True)
        for path in (folder/'a.zip',folder/'child/b.zip'):
            with zipfile.ZipFile(path,'w') as z:z.writestr(path.stem+'.txt',noise[:8])
        (folder/'plain.txt').write_text('说明')
        args=['batch','extract',folder,'--recursive','--layout',layout,'--dest',root/layout/'output']
        data=check(layout,*args,codes=(4,))
        assert sorted(i['status'] for i in data['children'])==['completed','completed','skipped']
        assert len([p for p in (root/layout).rglob('*.txt') if p.read_bytes()==noise[:8]])==2
    os.mkfifo(folder/'pipe.zip');(folder/'link.zip').symlink_to(folder/'a.zip')
    data=check('special',*args,'--dry-run')
    assert sum(i.get('status')=='unavailable' for i in data['children'])==2
    locked=root/'readonly';locked.mkdir();locked.chmod(0o500)
    try:
        check('read-only','create','readonly/no.zip','blob',codes=(1,3))
        assert not list(locked.iterdir())
    finally:locked.chmod(0o700)
    with tempfile.TemporaryDirectory(dir='/dev/shm',prefix='taba-cache-') as cache:
        results['devices']=[root.stat().st_dev,Path(cache).stat().st_dev]
        assert results['devices'][0]!=results['devices'][1]
        check('cross-device','create','cache.rar','blob','--cache-dir',cache)
        check('cache-extract','extract','cache.rar','--dest','cache-out')
        assert (root/'cache-out/blob').read_bytes()==noise and not list(Path(cache).iterdir())
    (root/'state').write_bytes(b'not a directory')
    check('blocked-state','create','untracked.zip','blob','--background',codes=(1,3))
    assert not (root/'untracked.zip').exists()
    print(json.dumps(results,ensure_ascii=False,indent=2))
