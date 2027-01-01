"""Additional phase 3 commands. The existing 16 scenarios remain mandatory."""
import hashlib
import io
import json
from pathlib import Path
import time
import zipfile

COMMANDS = ('OpenArchive', 'OpenWith', 'Edits', 'Append', 'CopyFiles', 'PasteFiles')
PAYLOAD = b'clipboard selection'
ORIGINAL = b'unchanged sibling'
ADDED = b'append source'


def prepare(work):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w') as inner:
        inner.writestr('doc.txt', PAYLOAD)
        inner.writestr('skip.txt', ORIGINAL)
    with zipfile.ZipFile(work / 'a.zip', 'w') as outer:
        outer.writestr('payload.bin', buf.getvalue())
        outer.writestr('sentinel', ORIGINAL)
    (work / 'new.txt').write_bytes(ADDED)


def verify(work, pasted, evidence=None):
    with zipfile.ZipFile(work / 'a.zip') as outer:
        assert outer.testzip() is None
        expected = {'payload.bin', 'sentinel'} | ({'doc.txt'} if pasted else set())
        assert sorted(outer.namelist()) == sorted(expected)
        assert outer.read('sentinel') == ORIGINAL
        if pasted:
            assert outer.read('doc.txt') == PAYLOAD
        with zipfile.ZipFile(io.BytesIO(outer.read('payload.bin'))) as inner:
            assert inner.testzip() is None
            assert sorted(inner.namelist()) == ['doc.txt', 'new.txt', 'skip.txt']
            assert inner.read('doc.txt') == PAYLOAD and inner.read('skip.txt') == ORIGINAL
            assert inner.read('new.txt') == ADDED
    assert (work / 'new.txt').read_bytes() == ADDED
    if evidence:
        if not pasted:
            assert (work / 'doc.txt').read_bytes() == PAYLOAD
        assert {p.name for p in work.iterdir()} == {'a.zip', 'new.txt'} | (set() if pasted else {'doc.txt'})
        record = dict(dest='outer' if pasted else 'disk', verified_sha256=[
            hashlib.sha256(data).hexdigest() for data in (PAYLOAD, ORIGINAL, ADDED)])
        (evidence / 'checked.json').write_text(json.dumps(record) + '\n')
    return {k: True for k in COMMANDS}


def terminal(t, mouse, work, out):
    def button(label, *keys):
        if mouse:
            t.click_button(label)
        else:
            t.key(*keys)

    def up():
        if mouse:
            t.click_text('↑', min_y=3, max_y=3)
        else:
            t.key('back')

    def select(name):
        if mouse:
            t.click(12, t.find(name, min_y=6)[1])
        else:
            t.move_to(name)

    t.wait_for('a.zip')
    if mouse:
        t.open_row('a.zip')
    else:
        t.move_to('a.zip')
        t.key('enter')
    t.wait_for('payload.bin')
    select('payload.bin')
    t.menu(mouse, 0, 9, '作为压缩包打开')
    t.wait_for('doc.txt')
    t.capture('nested', 'skip.txt')
    select('doc.txt')
    t.menu(mouse, 0, 10, '打开方式')
    t.wait_for('终端编辑器')
    t.capture('open-with', '明文副本')
    button('取消', 'esc')
    t.menu(mouse, 2, 10, '检查编辑')
    t.wait_for('没有可用的编辑副本')
    t.capture('edits', '没有可用的编辑副本')
    button('关闭', 'esc')
    before = (work / 'a.zip').read_bytes()
    for cancel in (True, False):
        t.menu(mouse, 1, 9, '追加到当前目录')
        t.wait_for('磁盘来源')
        t.paste('new.txt')
        button('确定', 'enter')
        t.wait_for('写入 1 项')
        t.capture('append-' + str(cancel), 'new.txt')
        if cancel:
            button('取消', 'esc')
            assert (work / 'a.zip').read_bytes() == before
        else:
            button('应用', 'right', 'enter')
            t.wait_for('已更新原包并读回验证')
            t.wait_for('new.txt')
            verify(work, False)
    select('doc.txt')
    t.menu(mouse, 0, 11, '复制文件')
    t.wait_for('本次会话复制')
    t.capture('copied', '本次会话复制')
    up()
    t.wait_for('sentinel')
    up()
    t.wait_for('a.zip')
    t.menu(mouse, 0, 12, '粘贴文件')
    t.wait_for('已选条目')
    t.settle()
    t.capture('paste', 'doc.txt')
    button('确定', 'enter')
    t.wait_for('解压到 · 完成')
    t.capture('pasted', 'doc.txt')
    button('关闭', 'esc')
    return verify(work, False, out)


def desktop(work, out, mode, trace, click, control, key, write, wait, capture):
    mouse = mode == 'mouse'

    def menu(group, index, identifier):
        if mouse:
            click([24, 85, 145][group], 15)
            wait('menu=Some(Main(')
            control(identifier, 'entries')
        else:
            key('F9', *['Right'] * group, *['Down'] * index, 'Return')

    def button(identifier, *keys):
        if mouse:
            control(identifier)
        else:
            key(*keys)

    def view(rows, boundary):
        until = time.monotonic() + 12
        while time.monotonic() < until:
            lines = trace.read_bytes()[boundary:].decode(errors='replace').splitlines()
            last = next((s for s in reversed(lines) if s.startswith('TABA_UI layout ')), '')
            if f' rows={rows} ' in last:
                wait('depth=0', 'busy=false', 'loading=false', after=boundary)
                return
            time.sleep(.06)
        raise RuntimeError('unexpected archive view', rows)

    def select():
        if mouse:
            click(100, 194)
        else:
            key('Home', 'Down')

    if mouse:
        click(100, 194, 2)
    else:
        key('Home', 'Down', 'Return')
    wait('depth=0', 'loading=false')
    time.sleep(.45)
    select()
    boundary = trace.stat().st_size
    menu(0, 9, 'OpenArchive')
    view(2, boundary)
    capture('nested')
    select()
    menu(0, 10, 'OpenWith')
    wait('field=program')
    capture('open-with')
    button('Close', 'Escape')
    wait('depth=0')
    menu(2, 11, 'Edits')
    wait('field=-', 'depth=1', 'busy=false')
    capture('edits')
    button('Ok', 'Escape')
    wait('depth=0')
    before = (work / 'a.zip').read_bytes()
    for cancel in (True, False):
        menu(1, 9, 'Append')
        wait('field=path')
        write('new.txt')
        button('Ok', 'Return')
        wait('field=-', 'depth=1', 'busy=false')
        capture('append-' + str(cancel))
        if cancel:
            button('Close', 'Escape')
            wait('depth=0')
            assert (work / 'a.zip').read_bytes() == before
        else:
            boundary = trace.stat().st_size
            button('Apply', 'Right', 'Return')
            view(3, boundary)
            verify(work, False)
    select()
    boundary = trace.stat().st_size
    menu(0, 11, 'CopyFiles')
    until = time.monotonic() + 10
    while b'TABA_UI files published' not in trace.read_bytes()[boundary:]:
        if time.monotonic() > until:
            raise RuntimeError('clipboard ownership')
        time.sleep(.04)
    capture('copied')
    boundary = trace.stat().st_size
    if mouse:
        click(110, 170, 2)
    else:
        key('BackSpace')
    view(2, boundary)
    menu(0, 12, 'PasteFiles')
    wait('depth=1', 'field=-', 'busy=false')
    capture('paste')
    boundary = trace.stat().st_size
    button('Confirm', 'Right', 'Return')
    wait('depth=2', 'busy=false', after=boundary)
    capture('paste-confirm')
    verify(work, False)
    boundary = trace.stat().st_size
    button('Confirm', 'Right', 'Return')
    wait('depth=1', 'busy=false', 'loading=false', after=boundary)
    capture('paste-result')
    verify(work, True)
    boundary = trace.stat().st_size
    button('Ok', 'Escape')
    view(3, boundary)
    capture('pasted')
    commands = trace.read_text(errors='replace').splitlines()
    assert all('TABA_UI command ' + name in commands for name in COMMANDS)
    return verify(work, True, out)


# The 36 baseline identifiers are fixed independently of the current registry.
# Seven more require their own file/command evidence on every package route.
BASELINE = frozenset("""
Open Enter Up Back Next Address History Refresh Exit Add Extract Test Preview
Delete Find Info Locate Actions Repair Tasks Select All Clear Invert Anchor Range
Filter Unfilter Settings Layout Reset Mouse CycleTheme CycleLanguage Help About
""".split())
REQUIRED = BASELINE | set(COMMANDS) | {'Salvage'}

# Keep the original independent evidence table intact. New workflows have their
# own inventory. They cannot substitute for a missing command in either group.
NAVIGATION = frozenset("""
NewTab DuplicateTab CloseTab ReopenTab PrevTab NextTab TabLeft TabRight DetachTab
Tree Favorite Favorites SaveSession RestoreSession Rename CutFiles CopyToTab MoveToTab
""".split())


def audit_registry(shared, documented):
    assert len(BASELINE) == 36 and len(REQUIRED) == 43
    assert len(NAVIGATION) == 18 and not REQUIRED.intersection(NAVIGATION)
    expected = REQUIRED | NAVIGATION | {'Integration'}
    for source, commands in [('Rust', shared), ('parity.md', documented)]:
        if len(commands) != len(expected) or set(commands) != expected:
            raise ValueError(f'{source} 命令定义重复或不同 {sorted(set(commands) ^ expected)}')
    return [cmd for cmd in documented if cmd in REQUIRED]


SUPPLEMENT = {301: '嵌套追加与文件传输', 302: '部分抢救', 303: '多缺卷重建'}


def audit(folder, gui, mouse, flow, checks):
    """An image alone is insufficient. Require actual commands and byte proofs."""
    label = 'mouse' if mouse else 'keyboard'
    prefix = label if gui else 'engine-' + label

    def regular(path):
        return path.is_file() and not path.is_symlink() and path.stat().st_size > 0

    def view(stage):
        file = folder / (prefix + '-' + stage + ('.png' if gui else '.txt'))
        return regular(file)

    proof = folder / 'checked.json'
    if not regular(proof):
        return False
    record = json.loads(proof.read_bytes())
    if gui:
        events = folder / 'events.txt'
        if not regular(events):
            return False
        lines = events.read_text().splitlines()
        commands = [line.removeprefix('TABA_UI command ') for line in lines if line.startswith('TABA_UI command ')]
    if flow == 301:
        stages = ('nested', 'open-with', 'edits', 'append-True', 'append-False', 'copied', 'paste', 'pasted')
        if gui:
            sequence = ['OpenArchive', 'OpenWith', 'Edits', 'Append', 'Append', 'CopyFiles', 'PasteFiles']
            if [cmd for cmd in commands if cmd in COMMANDS] != sequence or not view('clipboard-exit'):
                return False
            if not all(map(view, ('paste-confirm', 'paste-result'))):
                return False
            if not any(line.startswith('TABA_UI files published ') for line in lines):
                return False
            resolved = 'TABA_UI files archive-selection resolved'
            if lines.count(resolved) != 1 or lines.index(resolved) <= lines.index('TABA_UI command PasteFiles'):
                return False
        return (all(map(view, stages)) and checks == dict.fromkeys(COMMANDS, True)
                and record == {'dest': 'outer' if gui else 'disk', 'verified_sha256': [
                    hashlib.sha256(data).hexdigest() for data in (PAYLOAD, ORIGINAL, ADDED)]})
    multi = flow == 303
    stages = ('scope-True', 'scope-False', 'checked' if gui else 'result')
    if gui and commands.count('Repair' if multi else 'Salvage') != 2:
        return False
    hashes = record.get('verified_sha256', [])
    if multi:
        if len(hashes) != 3 or len(set(hashes)) != 3 or hashes != record.get('original_sha256'):
            return False
        if not all(len(x) == 64 and set(x) <= set('0123456789abcdef') for x in hashes):
            return False
    elif hashes != sorted(hashlib.sha256(bytes([n])*50000).hexdigest() for n in (1, 3)):
        return False
    return (all(map(view, stages)) and record.get('cancelled_first') is True
            and record.get('preserved') is True and checks == {
                'preserved': True, 'cancelled_first': True, 'multi' if multi else 'salvage': True})
