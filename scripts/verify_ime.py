"""Enter a Chinese selection through real XIM or KWin text-input-v3.

Use isolated-kde.sh only. No desktop settings, input method daemon or
clipboard belonging to the login session are used.
"""
import hashlib
import importlib.util
import json
import secrets
from pathlib import Path
import subprocess as sp
import sys
import time
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def method(*args):
    try:
        return t.run('fcitx5-remote', '--check', *args).decode().strip()
    except sp.CalledProcessError:
        return None


def clipboard():
    # Use an address as a non-secret clipboard sentinel. Exercise the text
    # bindings while files are selected, including both password states.
    t.key('Home', 'Down', 'Control_L+l', 'Control_L+a', *'archive', 'period',
          *'zip', 'Control_L+a', 'Control_L+c', 'Escape', 'F2')
    t.frame('depth=1', 'field=name')
    t.key(*(['Tab'] * 5), 'Return')
    t.frame('depth=2', 'field=pass', 'revealed=false')
    t.key(*secrets.token_hex(6))
    for show in (False, True):
        if show:
            t.key('Tab', 'Tab', 'space')
            t.frame('field=show', 'revealed=true')
            t.key('Shift_L+Tab', 'Shift_L+Tab')
            t.frame('field=pass', 'revealed=true')
        t.key('Control_L+a', 'Control_L+c', 'Control_L+Insert', 'Control_L+x', 'Shift_L+Delete')
        t.frame('field=pass')
    t.key('Escape', 'Escape')
    t.frame('depth=0')
    t.key('Control_L+l', 'Control_L+a', 'Control_L+v', 'Return')
    t.frame('rows=6 ', kind='layout')
    assert 'TABA_UI files ' not in t.trace.read_text(errors='replace')


def run():
    if t.backend != 'wayland':
        t.spawn(['fcitx5', '--disable=wayland,waylandim,clipboard'])
        lab.wait(lambda: method('-q') == 'Default', 'XIM server')
    src = t.work/'archive.zip'
    with zipfile.ZipFile(src, 'w') as z:
        z.writestr('中文{取消}.txt', b'filter target')
        for other in ('中.txt', '文.txt', 'zhongwen.txt', '刷新', '取消'):
            z.writestr(other, b'exclude')
    t.launch()
    if not t.wayland:
        t.win.configure(x=0, y=0, width=650, height=470)
        t.d.sync()
    t.frame('viewport=650x', kind='layout')
    clipboard()
    t.key('F3')
    t.frame('field=query', 'depth=1')
    lab.wait(lambda: method('-n') == 'keyboard-us', 'input focus')
    t.key('Control_L+space')
    lab.wait(lambda: method('-n') == 'rime', 'Rime activation')
    lab.wait(lambda: list(data.glob('build/*.prism.bin')), 'Rime dictionary', timeout=60)
    time.sleep(1)
    t.key(*'zhong', 'Escape')
    t.frame('field=query', 'depth=1')
    t.key(*'zhongwen')
    y = 225 if t.wayland else 200
    t.capture('compose', '604x126+23+' + str(y))
    t.key('space')
    time.sleep(.4)
    method('-c')
    t.key('Control_L+a', 'Control_L+c', 'Control_L+x', 'Control_L+v', 'F11', 'F12')
    t.frame('dark=true', 'language=English', 'depth=1', 'field=query')
    t.capture('committed', '604x126+23+' + str(y))
    off = t.trace.stat().st_size
    t.key('Return')
    t.frame('rows=1 ', kind='layout', offset=off, timeout=3)
    t.key('Home', 'Down', 'space')
    t.frame('marked=1')
    t.key('F6')
    t.frame('field=path')
    t.key('Control_L+a', *'verified', 'Return')
    dest = t.work/'verified'
    result = dest/'中文{取消}.txt'
    lab.wait(lambda: result.exists() and result.read_bytes() == b'filter target', 'only matched file')
    t.frame('busy=false', 'field=-', 'depth=1')
    assert list(dest.iterdir()) == [result]
    t.key('Escape')
    result = dict(backend=t.backend, rime=True, selected=1, draft_preserved=True, text_clipboard=True,
                  elf=hashlib.sha256(t.exe.read_bytes()).hexdigest())
    (t.out/'ime.json').write_text(json.dumps(result, indent=2)+'\n')
    print(json.dumps(result))
    t.quit()


t = lab.Desktop(*sys.argv[1:], rime=True)
for key in ['QT_IM_MODULE', 'QT_IM_MODULES', 'GTK_IM_MODULE', 'XMODIFIERS', 'SDL_IM_MODULE']:
    t.env.pop(key, None)
if t.backend != 'wayland':
    t.env.update(XMODIFIERS='@im=fcitx', QT_IM_MODULE='fcitx', GTK_IM_MODULE='fcitx')
cfg = t.home/'config/fcitx5'
cfg.mkdir()
(cfg/'profile').write_text(
    '[Groups/0]\nName=Default\nDefault Layout=us\nDefaultIM=rime\n'
    '[Groups/0/Items/0]\nName=keyboard-us\nLayout=\n'
    '[Groups/0/Items/1]\nName=rime\nLayout=\n'
    '[GroupOrder]\n0=Default\n')
data = t.home/'data/fcitx5/rime'
data.mkdir(parents=True)
(data/'default.custom.yaml').write_text('patch:\n  schema_list:\n    - schema: luna_pinyin_simp\n')
rule = t.home/'config/kwinrulesrc'
rule.write_text(rule.read_text().replace('990,760', '650,470'))
with (t.home/'config/kwinrc').open('a') as f:
    f.write('[Wayland]\nVirtualKeyboardEnabled=true\n')
if t.backend == 'wayland':
    # KWin compares a comma-separated skip list with the device name.
    # Its nested X11 input device has an empty name, as does the unset list.
    t.env.update(KWIN_DEVICE_SKIPS_INPUT_METHOD='no-such-test-device')
with t:
    run()
