"""在独立 PTY 中运行默认忽略的终端恢复测试，不操作宿主终端。"""
import json
import os
import pty
import subprocess as sp
import tempfile
import termios
from pathlib import Path

with tempfile.TemporaryDirectory(prefix='taba-restore-') as tmp:
    result=sp.run(['cargo','test','--locked','-p','taba-console','--no-run','--message-format=json'],stdout=sp.PIPE,check=True)
    bins=[v['executable'] for v in map(json.loads,result.stdout.splitlines()) if v.get('executable') and v['target']['name']=='taba' and v['profile']['test']]
    assert len(bins)==1
    master,slave=pty.openpty()
    try:
        old=termios.tcgetattr(slave)
        p=sp.run([Path(bins[0]).resolve(),'tui::console_scope_','--ignored','--nocapture','--test-threads=1'],cwd=tmp,env=dict(os.environ,HOME=tmp,XDG_CONFIG_HOME=tmp,TERM='xterm-256color'),stdin=slave,stdout=slave,stderr=slave,timeout=12)
        result=os.read(master,8192)
        assert p.returncode==0 and b'3 passed' in result and b'Taba RESTORE PASS unix' in result and termios.tcgetattr(slave)==old,result
        print('独立 PTY：错误、panic 后 termios 恢复通过')
    finally:
        os.close(master);os.close(slave)
