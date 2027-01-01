"""从独立 PTY 用交替输入选择并提取，不向纯路线填充结果。"""
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import zipfile

spec = importlib.util.spec_from_file_location('pty_linux', Path(__file__).with_name('pty_linux.py'))
ui = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ui)
ui.exe = Path(sys.argv[1]).resolve(strict=True)
ui.output = Path(sys.argv[2]).resolve(strict=True)
ui.mode = 'mixed'
with tempfile.TemporaryDirectory(prefix='mixed26-') as temp:
    root = Path(temp)
    (root/'run').mkdir()
    cwd = root/'样本'
    dest = cwd/'输出'
    dest.mkdir(parents=True)
    (cwd/ui.fixture.name).write_bytes(ui.fixture.read_bytes())
    terminal = ui.Terminal(cwd, env=ui.base_env(root), prefix='mixed', root=root)
    try:
        terminal.wait_for(ui.fixture.name)
        terminal.open_row(ui.fixture.name)
        terminal.wait_for('Drivers')
        terminal.key('enter','down','enter')
        terminal.wait_for('打印机.inf')
        terminal.click_mark('打印机.cat')
        terminal.mark_by_name('打印机.inf')
        terminal.capture('marked','打印机.cat')
        terminal.click_button('解压到')
        terminal.wait_for('目的地')
        terminal.paste('输出')
        terminal.capture('extract','输出')
        terminal.key('enter')
        terminal.wait_for('解压到 · 完成')
        terminal.capture('result','完成')
        terminal.click_button('关闭')
        terminal.key('back','back','back')
        terminal.wait_for(ui.fixture.name)
        terminal.capture('return',ui.fixture.name)
        with zipfile.ZipFile(ui.fixture) as z:
            expected = {name:z.read('Drivers/x64/'+name) for name in ('打印机.cat','打印机.inf')}
        if {str(f.relative_to(dest)):f.read_bytes() for f in dest.rglob('*') if f.is_file()} != expected:
            raise RuntimeError('交替输入后的输出集合或内容变化')
        # 先验证受限终端的菜单入口，再向同一个私有 PTY 投递右键协议。
        terminal.move_to(ui.fixture.name)
        terminal.resize(80,24)
        terminal.wait_for(ui.fixture.name)
        terminal.capture('80x24',ui.fixture.name)
        terminal.key('m')
        terminal.capture('restricted-menu','打开')
        terminal.key('esc')
        terminal.resize(60,16)
        terminal.wait_for(ui.fixture.name)
        terminal.capture('narrow',ui.fixture.name)
        terminal.resize(44,11)
        terminal.wait_for('57');terminal.capture('below-minimum','57')
        terminal.resize(120,40)
        terminal.wait_for(ui.fixture.name)
        restored=terminal.capture('restored',ui.fixture.name)
        if '已选 1 项' not in restored:raise RuntimeError('窗口恢复后丢失原来选区')
        terminal.click_text('操作',max_y=2)
        terminal.click_text('选择与高级操作')
        terminal.capture('alternative','切换标记')
        terminal.key('esc','esc')
        x,y,_=terminal.find(ui.fixture.name,min_y=5)
        os.write(terminal.fd,f'\x1b[<2;{x};{y}M\x1b[<2;{x};{y}m'.encode())
        terminal.counts['mouse']+=1
        terminal.wait_for('选择与高级操作')
        terminal.click_text('选择与高级操作')
        terminal.wait_for('切换标记');terminal.capture('right-click','切换标记')
        terminal.click_text('切换标记')
        terminal.wait_for('已选 0 项')
        terminal.capture('cleared-after-resize','已选 0 项')
        terminal.click_text('操作',max_y=2)
        # 空选区打开操作菜单会先标记当前项，避免默认提取整个目录。
        terminal.capture('alternative-again','已选 1 项')
        terminal.click_text('选择与高级操作')
        terminal.click_text('切换标记')
        terminal.capture('after-alternative','已选 0 项')
        terminal.key('space')
        terminal.wait_for('已选 1 项')
        terminal.capture('marked-after-resize','已选 1 项')
        terminal.menu(False,0,8,'退出')
        if terminal.process.wait(timeout=5) != 0:
            raise RuntimeError('终端未正常退出')
        print(json.dumps(dict(elf=ui.digest(ui.exe),checks=dict(content_match=True,resize_restore=True,restricted_menu=True,context_mark=True),**terminal.counts)))
    finally:
        terminal.close()
