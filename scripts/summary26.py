"""从严格汇总通过的本地证据导出可提交的字段，拒绝原始输出、个人路径和自由文本。"""
import json
from pathlib import Path
import re
import sys

source = Path(sys.argv[1]).resolve(strict=True)
dest = Path(sys.argv[2])
data = json.loads((source / 'matrix.json').read_text())
columns = {'full/gui-mouse', 'full/gui-keys', 'full/tui-mouse', 'full/tui-keys'}
expected = {(col, n) for col in columns for n in range(1, 17)}
if len(data['cells']) != len(expected) or {(c['column'], c['id']) for c in data['cells']} != expected:
    sys.exit('缺列、重复或编号异常')
if data['summary'] != {col: {'通过': 16} for col in columns}:
    sys.exit('未全部通过')


def check_path(value):
    if not re.fullmatch(r'(?:[0-9]{2}-all/)?full/(?:gui|tui)-(?:mouse|keys)-[0-9]+/run.json', value):
        sys.exit('意外证据路径')
    return value


cells = []
for cell in data['cells']:
    if cell['status'] != '通过' or cell['missing'] or not cell['runs']:
        sys.exit('存在缺证格')
    row = {key: cell[key] for key in ('column', 'id', 'package_sha256', 'elf_sha256', 'status')}
    if any(not re.fullmatch('[a-f0-9]{64}', row[k]) for k in ('package_sha256', 'elf_sha256')):
        sys.exit('程序摘要异常')
    row['runs'] = []
    for run in cell['runs']:
        actions = {k: run['actions'][k] for k in ('mouse', 'keys', 'text')}
        if run['failed'] or not all(type(v) is int and v >= 0 for v in actions.values()):
            sys.exit('动作证据异常')
        if type(run['seconds']) not in (int, float) or not 0 < run['seconds'] < 3600:
            sys.exit('耗时异常')
        row['runs'].append(dict(evidence=check_path(run['evidence']), actions=actions, seconds=run['seconds']))
    cells.append(row)

commands = data['command_audit']
import runpy
phase30 = runpy.run_path(str(Path(__file__).with_name('routes30.py')))
if data.get('supplement') != {col: {'301': True, '302': True, '303': True} for col in columns}:
    sys.exit('新增专项缺证')
if len(commands) != 43 or set(commands) != phase30['REQUIRED'] or set(commands) != set(data['command_evidence']):
    sys.exit('命令附表不完整')
links = {}
for cmd, results in commands.items():
    if not re.fullmatch('[A-Za-z]+', cmd) or set(results) != columns:
        sys.exit('命令名称或列异常')
    links[cmd] = {}
    for col, status in results.items():
        if cmd == 'Mouse' and '/gui-' in col and status == '确实不适用':
            continue
        if status != '通过':
            sys.exit('命令缺证')
        link = data['command_evidence'][cmd][col]
        evidence = check_path(link['evidence'])
        if not any(row['column'] == col and row['id'] == link['scenario'] and
                   any(run['evidence'] == evidence for run in row['runs']) for row in cells):
            sys.exit('命令证据与单元格不对应')
        links[cmd][col] = dict(evidence=evidence, scenario=link['scenario'])

result = dict(summary=data['summary'], cells=cells, command_audit=commands, command_evidence=links, supplement=data['supplement'])
dest.mkdir(parents=True, exist_ok=True)
with (dest / 'matrix.json').open('x') as stream:
    json.dump(result, stream, ensure_ascii=False, indent=2, allow_nan=False)
    stream.write('\n')
with (dest / 'matrix.md').open('x') as stream:
    stream.write('# Linux 双包自动化回归\n\n[动作计数、耗时与命令证据](matrix.json)按本地批次的相对路径索引。共用流程不重复累加。\n\n')
    for title, rows in [('场景', {f'{n:02}': {c['column']: c['status'] for c in cells if c['id'] == n} for n in range(1, 17)}), ('命令', commands)]:
        if title == '命令':stream.write('\n')
        stream.write('|' + title + '|' + '|'.join(data['summary']) + '|\n|' + '---|' * (1 + len(data['summary'])) + '\n')
        for label, values in rows.items():
            stream.write('|' + label + '|' + '|'.join(values[k] for k in data['summary']) + '|\n')
