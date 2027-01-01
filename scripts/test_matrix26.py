"""使用本轮真实候选证据的副本做反例，不改写原始目录。"""
import json
import runpy
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

SOURCE = Path(sys.argv.pop(1))
SCRIPT = Path(__file__).with_name('matrix25.py')


class CommandRegistry(unittest.TestCase):
    def test_original_commands_and_navigation_are_independently_required(self):
        routes = runpy.run_path(str(SCRIPT.with_name('routes30.py')))
        audit = routes['audit_registry']
        shared = sorted(routes['REQUIRED'] | routes['NAVIGATION'] | {'Integration'})
        self.assertEqual(audit(shared, shared), sorted(routes['REQUIRED']))
        for name in ('Preview', 'Edits', 'Salvage', 'MoveToTab', 'DuplicateTab', 'Integration'):
            missing = [cmd for cmd in shared if cmd != name]
            for invalid in (missing, missing + ['NewTab'], missing + ['Unregistered']):
                with self.subTest(name=name, length=len(invalid)):
                    with self.assertRaises(ValueError):
                        audit(invalid, shared)
                    with self.assertRaises(ValueError):
                        audit(shared, invalid)


class Audit(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        shutil.copy(SOURCE / 'full-files.json', self.root)
        self.folder = self.root / 'full/gui-mouse-1'
        shutil.copytree(SOURCE / 'full/gui-mouse-1', self.folder)
        self.runfile = self.folder / 'run.json'

    def check_cell(self, expected):
        proc = subprocess.run([sys.executable, '-I', SCRIPT, self.root, '--phase26'], capture_output=True, text=True)
        self.assertNotEqual(proc.returncode, 0, '单格不能成为全量通过')
        data = json.loads((self.root / 'matrix.json').read_text())
        self.assertEqual(len(data['cells']), 64)
        row = next(r for r in data['cells'] if r['column']=='full/gui-mouse' and r['id']==3)
        self.assertEqual(row['status'], expected)
        if expected != '通过':
            self.assertIn('full/gui-mouse/03', proc.stderr)

    def test_shared_flow_does_not_credit_unselected_scenario(self):
        plan=self.folder.parent/'gui-mouse-plan.json'
        plan.write_text(json.dumps({'1':[{'flow':1}]}))
        self.check_cell('未测试')

    def test_positive(self):
        self.check_cell('通过')

    def test_appearance_needs_persistence_and_screen_evidence(self):
        source = SOURCE/'01-all' if (SOURCE/'01-all').exists() else SOURCE
        name = 'tui-keys-102'
        folder = self.root/'full'/name
        shutil.copytree(source/'full'/name, folder)
        for victim, expected in [(None, ('通过', '通过')),
                                 ('engine-keyboard-language.txt', ('通过', '未测试')),
                                 ('appearance.json', ('未测试', '未测试'))]:
            if victim:
                (folder/victim).unlink()
            self.check_cell('通过')
            commands = json.loads((self.root/'matrix.json').read_text())['command_audit']
            self.assertEqual(tuple(commands[cmd]['full/tui-keys'] for cmd in
                                   ('CycleTheme', 'CycleLanguage')), expected)

    def test_missing_column(self):
        shutil.rmtree(self.folder)
        self.check_cell('未测试')

    def test_missing_result(self):
        (self.folder/'mouse-result.png').unlink()
        self.check_cell('失败')

    def test_grouped_output(self):
        source = SOURCE/'grouped' if (SOURCE/'grouped').exists() else SOURCE
        for flow in (9,91,92,93):
            name=f'tui-keys-{flow}'
            shutil.copytree(source/'full'/name, self.root/'full'/name)
        group=self.root/'full/tui-keys-92/group.json'
        for expected in ('通过','部分通过'):
            if expected=='部分通过':
                record=json.loads(group.read_text())
                record['sha256']='0'*64
                group.write_text(json.dumps(record))
            self.check_cell('通过')
            rows=json.loads((self.root/'matrix.json').read_text())['cells']
            cell=next(r for r in rows if r['column']=='full/tui-keys' and r['id']==9)
            self.assertEqual(cell['status'],expected)

    def test_delete_requires_both_cancellations(self):
        source = SOURCE/'delete' if (SOURCE/'delete').exists() else SOURCE
        name='tui-keys-12'
        folder=self.root/'full'/name
        shutil.copytree(source/'full'/name,folder)
        for expected in ('通过','部分通过'):
            if expected=='部分通过':(folder/'engine-keyboard-7z-cancel2.txt').unlink()
            self.check_cell('通过')
            rows=json.loads((self.root/'matrix.json').read_text())['cells']
            cell=next(r for r in rows if r['column']=='full/tui-keys' and r['id']==12)
            self.assertEqual(cell['status'],expected)

    def test_desktop_search(self):
        source=next((SOURCE/name for name in ('04-all','desktop04') if (SOURCE/name).is_dir()),SOURCE)
        folder=self.root/'full/gui-keys-3'
        shutil.copytree(source/'full/gui-keys-3',folder)
        for expected in ('通过','部分通过'):
            if expected=='部分通过':
                record=json.loads((folder/'observed.json').read_text())
                record['preview']='wrong'
                (folder/'observed.json').write_text(json.dumps(record))
            self.check_cell('通过')
            rows=json.loads((self.root/'matrix.json').read_text())['cells']
            cell=next(r for r in rows if r['column']=='full/gui-keys' and r['id']==4)
            self.assertEqual(cell['status'],expected)

    def test_desktop_creation(self):
        source=SOURCE/'desktop05' if (SOURCE/'desktop05').exists() else SOURCE
        for flow in (51,52,53,54):
            name=f'gui-mouse-{flow}'
            shutil.copytree(source/'full'/name,self.root/'full'/name)
        for missing in (None,'字典','重名'):
            if missing=='字典':
                file=self.root/'full/gui-mouse-53/volumes.json'
                record=json.loads(file.read_text())
                record['sha256']='0'*64
                file.write_text(json.dumps(record))
            if missing=='重名':(self.root/'full/gui-mouse-54/mouse-rejected.png').unlink()
            self.check_cell('通过')
            rows=json.loads((self.root/'matrix.json').read_text())['cells']
            cell=next(r for r in rows if r['column']=='full/gui-mouse' and r['id']==5)
            if missing:self.assertIn(missing,cell['missing'])
            else:self.assertEqual(cell['status'],'通过')

    def test_settings_requires_matching_request(self):
        name='tui-mouse-6'
        folder=self.root/'full'/name
        shutil.copytree(SOURCE/'full'/name,folder)
        for changed in (False,True):
            if changed:
                screen=folder/'engine-mouse-after-error.txt'
                screen.write_text(screen.read_text().replace('标准','最快'))
            self.check_cell('通过')
            rows=json.loads((self.root/'matrix.json').read_text())['cells']
            cell=next(r for r in rows if r['column']=='full/tui-mouse' and r['id']==6)
            if changed:self.assertIn('请求一致',cell['missing'])
            else:self.assertEqual(cell['status'],'通过')

    def test_mixed_requires_two_input_types(self):
        name='tui-mouse-3'
        shutil.copytree(SOURCE/'full'/name,self.root/'full'/name)
        shutil.copytree(SOURCE/'mixed',self.root/'mixed')
        for changed in (False,True):
            if changed:
                path=self.root/'mixed/full/tui/run.json'
                index=self.root/'mixed/mixed.json'
                records=json.loads(index.read_text())
                item=next(r for r in records if r['label']=='full-tui-mixed')
                item['result']['mouse']=0
                index.write_text(json.dumps(records))
                path.write_text(json.dumps(item))
            self.check_cell('通过')
            rows=json.loads((self.root/'matrix.json').read_text())['cells']
            cell=next(r for r in rows if r['column']=='full/tui-mouse' and r['id']==2)
            self.assertEqual('混合切换' in cell['missing'],changed)

    def test_queue_clear_requires_confirmation_and_result(self):
        for flow in (15,151):
            name=f'gui-mouse-{flow}'
            folder=self.root/'full'/name
            shutil.copytree(SOURCE/'full'/name,folder)
        for stage in (None,'clear','cleared'):
            if stage:
                image=folder/f'mouse-{stage}.png'
                image.unlink()
            self.check_cell('通过')
            rows=json.loads((self.root/'matrix.json').read_text())['cells']
            cell=next(r for r in rows if r['column']=='full/gui-mouse' and r['id']==15)
            if stage:
                self.assertIn('清历史',cell['missing'])
                shutil.copy(SOURCE/'full'/name/image.name,image)
            else:self.assertEqual(cell['status'],'通过')

    def test_takeover_requires_pause_and_resume(self):
        source=SOURCE/'14-all' if (SOURCE/'14-all').exists() else SOURCE
        for flow in (14,141,142):
            name=f'tui-keys-{flow}'
            shutil.copytree(source/'full'/name,self.root/'full'/name)
        for stage in (None,'paused','resumed'):
            if stage:
                image=self.root/'full/tui-keys-141'/f'engine-keyboard-{stage}.txt'
                image.unlink()
            self.check_cell('通过')
            rows=json.loads((self.root/'matrix.json').read_text())['cells']
            cell=next(r for r in rows if r['column']=='full/tui-keys' and r['id']==14)
            if stage:
                self.assertIn('控制',cell['missing'])
                shutil.copy(source/'full/tui-keys-141'/image.name,image)
            else:self.assertEqual(cell['status'],'通过')

    def test_phase30_requires_content_and_action_evidence(self):
        for flow in (301,302,303):
            name = f'gui-keys-{flow}'
            source = SOURCE / ('12-all' if flow == 301 else '08-all')
            if not source.is_dir():
                source = SOURCE
            folder = self.root/'full'/name
            shutil.copytree(source/'full'/name, folder)
            for changed in ((False, True, 'selection') if flow == 301 else (False, True)):
                if changed:
                    if flow == 301:
                        events = folder/'events.txt'
                        missing = 'TABA_UI files archive-selection resolved' if changed == 'selection' else 'TABA_UI command CopyFiles'
                        events.write_text((source/'full'/name/'events.txt').read_text().replace(missing, ''))
                    else:
                        proof = folder/'checked.json'
                        data = json.loads(proof.read_text())
                        data['verified_sha256'][0] = '0' * 64
                        proof.write_text(json.dumps(data))
                self.check_cell('通过')
                report = json.loads((self.root/'matrix.json').read_text())
                self.assertIs(report['supplement']['full/gui-keys'][str(flow)], not changed)
                if flow in (301, 302):
                    command = 'Append' if flow == 301 else 'Salvage'
                    status = report['command_audit'][command]['full/gui-keys']
                    self.assertEqual(status == '通过', not changed)

    def test_phase26_evidence_loss(self):
        # 只在临时副本中删证，原始批次保持只读。
        cases = [(7, range(70,80), '75/engine-keyboard-result.txt', '六档'),
                 (8, [8], '8/engine-keyboard-retry.txt', '错密'),
                 (10, [10], '10/engine-keyboard-confirm.txt', '确认替换'),
                 (13, [131], '131/foreground.json', '停工采样')]
        for number, flows, victim, label in cases:
            source = SOURCE / f'{number:02}-all'
            if not source.is_dir():source=SOURCE
            for flow in flows:
                name=f'tui-keys-{flow}'
                shutil.copytree(source/'full'/name,self.root/'full'/name)
            for changed in (False,True):
                if changed:
                    file=self.root/'full'/('tui-keys-'+victim)
                    if number==13:
                        record=json.loads(file.read_text())
                        record['samples']['cancel'][-1][1]+=1
                        file.write_text(json.dumps(record))
                    else:file.unlink()
                self.check_cell('通过')
                cells=json.loads((self.root/'matrix.json').read_text())['cells']
                row=next(r for r in cells if r['column']=='full/tui-keys' and r['id']==number)
                self.assertEqual(label in row['missing'],changed,label)

    def test_missing_or_changed_delivery_records(self):
        for number,flows in [(7,[7]),(10,[10]),(13,[4,131])]:
            source=SOURCE/f'{number:02}-all'
            if not source.is_dir():source=SOURCE
            for flow in flows:
                name=f'tui-mouse-{flow}'
                shutil.copytree(source/'full'/name,self.root/'full'/name)
        directory=self.root/'full'
        self.check_cell('通过')
        def missing(number):
            cells=json.loads((self.root/'matrix.json').read_text())['cells']
            return next(row['missing'] for row in cells if row['column']=='full/tui-mouse' and row['id']==number)
        for number,label in [(7,'双文件读回'),(10,'成功项不变'),(13,'暂停')]:
            self.assertNotIn(label,missing(number))
        record=directory/'tui-mouse-7/readback.json'
        data=json.loads(record.read_text());del data['a.txt'];record.write_text(json.dumps(data))
        record=directory/'tui-mouse-10/mixed-batch.json'
        data=json.loads(record.read_text());data['after'][1]+=1;record.write_text(json.dumps(data))
        (directory/'tui-mouse-131/engine-mouse-cancel-paused.txt').unlink()
        self.check_cell('通过')
        for number,label in [(7,'双文件读回'),(10,'成功项不变'),(13,'暂停')]:
            self.assertIn(label,missing(number))

    def test_navigation_needs_the_actual_folder_on_both_input_routes(self):
        keyboard = self.folder.parent/'gui-keys-1'
        shutil.copytree(SOURCE/'full/gui-keys-1', keyboard)
        for valid in (True, False):
            if not valid:
                shutil.copyfile(keyboard/'keyboard-main.png', keyboard/'keyboard-folder.png')
            self.check_cell('通过')
            audit = json.loads((self.root/'matrix.json').read_text())['command_audit']
            for command in ('Enter', 'Up'):
                self.assertEqual(audit[command]['full/gui-mouse'], '通过')
                self.assertEqual(audit[command]['full/gui-keys'], '通过' if valid else '未测试')

    def test_empty_image(self):
        next(self.folder.glob('*.png')).write_bytes(b'')
        self.check_cell('失败')

    def test_invalid_records(self):
        original = self.runfile.read_text()
        for change in ('old','mixed','missing','empty','wrong-package','boolean','nan'):
            with self.subTest(change=change):
                row=json.loads(original)
                if change=='old': row['result']['elf']='0'*64
                if change=='boolean': row['result']['mouse']=True
                if change=='nan': row['seconds']=float('nan')
                if change=='mixed': row['result']['keys']=1
                if change=='missing': del row['result']['checks']['content_match']
                if change=='empty': row['result']={}
                if change=='wrong-package': row['package_sha256']='0'*64
                self.runfile.write_text(json.dumps(row))
                self.check_cell('部分通过' if change=='missing' else '失败')


if __name__=='__main__':
    unittest.main()
