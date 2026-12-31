"""Verify real Taba RAR volume creation and REV recovery with synthetic data."""
import hashlib
import json
import os
from pathlib import Path
import random
import re
import shutil
import subprocess
import sys
import tempfile


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def snapshot(folder):
    return {path.name: sha(path) for path in folder.iterdir() if path.is_file()}


def inventory(folder):
    result = {}
    for path in folder.rglob('*'):
        assert not path.is_symlink(), path
        if path.is_file():
            result[path.relative_to(folder).as_posix()] = sha(path)
    return result


def indexed(paths, pattern):
    found = []
    for path in paths:
        match = re.search(pattern, path.name, re.IGNORECASE)
        assert match, path
        found.append((int(match.group(1)), path))
    found.sort()
    assert [index for index, _ in found] == list(range(1, len(found) + 1)), found
    return [path for _, path in found]


def main():
    assert len(sys.argv) == 2, 'usage: verify_rar_volumes.py TABA'
    exe = Path(sys.argv[1]).resolve(strict=True)
    assert exe.is_file() and os.access(exe, os.X_OK), exe

    proof = {'categories': {}, 'details': {}}
    with tempfile.TemporaryDirectory(prefix='taba-rar-volumes-') as temp:
        root = Path(temp)
        env = dict(os.environ, HOME=temp, XDG_CONFIG_HOME=temp, XDG_STATE_HOME=temp,
                   XDG_RUNTIME_DIR=temp, USERPROFILE=temp, TMPDIR=temp)
        env.pop('RAR', None)

        def invoke(*args):
            run = subprocess.run([exe, *map(str, args), '--json'], cwd=root, env=env,
                                 input=b'', capture_output=True, timeout=120)
            assert not run.stderr, run.stderr
            doc = json.loads(run.stdout)
            assert doc['command'] == args[0] and doc['schema_version'] == 1, doc
            return run, doc

        def call(*args):
            run, doc = invoke(*args)
            assert run.returncode == 0 and doc['status'] == 'ok' and doc['error'] is None, doc
            return doc['data']

        def rejected(code, *args):
            run, doc = invoke(*args)
            assert run.returncode != 0 and doc['status'] == 'error', doc
            assert doc['error'] and doc['error']['code'] == code, doc
            return doc['error']

        engine_data = call('engines', '--matrix')
        rar = engine_data['rar']
        matrix_rar = next(row for row in engine_data['formats'] if row['format'] == 'rar')
        rar_path = Path(rar['path']).resolve(strict=True)
        assert rar['available'] and rar['create'] and rar['version'], 'install an official RAR with REV support'
        assert all(matrix_rar['parameters'][key] for key in (
            'dictionary', 'threads', 'volumes', 'recovery_record', 'recovery_volumes'
        )), matrix_rar
        assert rar['sfx'] is False and rar['sfx_reason'] == 'rar.sfx_trial', rar
        identity = subprocess.run([rar_path], cwd=root, env=env, input=b'',
                                  capture_output=True, timeout=15)
        identity_text = (identity.stdout + identity.stderr).decode(errors='replace')
        assert f"RAR {rar['version']}" in identity_text and 'Trial version' in identity_text, 'requires an independently installed trial, with version matching the live probe'
        proof['categories']['engine_matrix'] = 'passed'
        proof['details']['rar'] = {'version': rar['version'], 'trial': True}

        source = root / 'sources'
        source.mkdir()
        generator = random.Random(19)
        payloads = {
            'a.bin': generator.randbytes(1_100_000),
            'b.bin': generator.randbytes(1_200_000),
            'notes.txt': ('synthetic Taba RAR volume evidence\n' * 5000).encode(),
        }
        for name, data in payloads.items():
            (source / name).write_bytes(data)
        expected = {name: hashlib.sha256(data).hexdigest() for name, data in payloads.items()}

        archive = root / 'evidence.rar'
        created = call(
            'create', archive, *(source / name for name in payloads),
            '--format', 'rar', '--volume-size', '512KiB', '--dict-size', '1MiB',
            '--threads', '2', '--recovery-percent', '5', '--recovery-volumes', '2',
            '--test-after',
        )
        completed = [Path(path) for path in created['completed']]
        data_parts = indexed([path for path in completed if path.suffix.lower() == '.rar'],
                             r'\.part(\d+)\.rar$')
        rev_parts = indexed([path for path in completed if path.suffix.lower() == '.rev'],
                            r'\.part(\d+)\.rev$')
        assert len(data_parts) >= 4 and len(rev_parts) == 2, (data_parts, rev_parts)
        compression = created['compression']
        assert compression['dictionary_limit'] == 1024 * 1024, compression
        assert compression['volume_count'] == len(data_parts), compression
        listing = call('list', data_parts[0])
        members = {entry['path']: entry for entry in listing['entries'] if entry['type'] == 'file'}
        assert set(members) == set(expected), members
        assert listing['format'] == 'rar5' and len(listing['parts']) == len(data_parts), listing
        call('test', data_parts[0])
        proof['categories']['create_options_and_test_after'] = 'passed'
        proof['details']['volume_count'] = len(data_parts)
        proof['details']['recovery_volume_count'] = len(rev_parts)

        readback = root / 'independent-readback'
        readback.mkdir()
        extracted = subprocess.run(
            [rar_path, 'x', '-cfg-', '-@', '-idq', '-o-', '--', str(data_parts[0]), f'{readback}{os.sep}'],
            cwd=root, env=env, input=b'', capture_output=True, timeout=90,
        )
        assert extracted.returncode == 0, (extracted.stdout, extracted.stderr)
        assert inventory(readback) == expected, inventory(readback)
        proof['categories']['independent_cli_byte_readback'] = 'passed'
        proof['details']['verified_files'] = len(expected)

        def copy_group(destination, missing=(), include_recovery=True):
            destination.mkdir()
            for index, path in enumerate(data_parts):
                if index not in missing:
                    shutil.copyfile(path, destination / path.name)
            if include_recovery:
                for path in rev_parts:
                    shutil.copyfile(path, destination / path.name)

        bad_dir = root / 'bad-volume'
        copy_group(bad_dir, include_recovery=False)
        damaged = bad_dir / data_parts[len(data_parts) // 2].name
        damaged_bytes = bytearray(damaged.read_bytes())
        damaged_bytes[len(damaged_bytes) // 2] ^= 0x80
        damaged.write_bytes(damaged_bytes)
        bad_before = snapshot(bad_dir)
        bad_error = rejected('corrupt', 'test', bad_dir / data_parts[0].name)
        assert snapshot(bad_dir) == bad_before
        proof['categories']['bad_volume_test_rejected'] = 'passed'
        proof['details']['bad_volume_error'] = bad_error['code']

        missing_dir = root / 'missing-volume'
        missing_index = 1
        copy_group(missing_dir, missing={missing_index})
        missing_before = snapshot(missing_dir)
        missing_error = rejected('missing_volume', 'test', missing_dir / data_parts[0].name)
        assert missing_error['path'] == str(missing_dir / data_parts[0].name), missing_error
        assert snapshot(missing_dir) == missing_before
        proof['categories']['missing_volume_diagnostic'] = 'passed'

        one_dir = root / 'repair-one-input'
        one_missing = 2
        copy_group(one_dir, missing={one_missing})
        one_before = snapshot(one_dir)
        one_plan = call('repair', one_dir / data_parts[0].name, '--plan')
        assert one_plan['missing'] == [data_parts[one_missing].name], one_plan
        assert len(one_plan['usable']) == len(rev_parts) and one_plan['required_bytes'] > 0, one_plan
        single_output_dir = root / 'repair-one-output'
        single_output_dir.mkdir()
        single_output = single_output_dir / data_parts[one_missing].name
        call('repair', one_dir / data_parts[0].name, '--output', single_output)
        assert sha(single_output) == sha(data_parts[one_missing]), 'single REV reconstruction mismatch'
        assert snapshot(one_dir) == one_before
        single_assembled = root / 'repair-one-assembled'
        single_assembled.mkdir()
        for index, path in enumerate(data_parts):
            shutil.copyfile(single_output if index == one_missing else one_dir / path.name,
                            single_assembled / path.name)
        call('test', single_assembled / data_parts[0].name)
        proof['categories']['repair_single_volume'] = 'passed'
        proof['categories']['rev_actual_reconstruction'] = 'passed'

        group_dir = root / 'repair-group-input'
        group_missing = {0, 3}
        copy_group(group_dir, missing=group_missing)
        group_before = snapshot(group_dir)
        group_source = next(group_dir / path.name for i, path in enumerate(data_parts)
                            if i not in group_missing)
        group_plan = call('repair', group_source, '--plan')
        assert group_plan['missing'] == [data_parts[i].name for i in sorted(group_missing)], group_plan
        assert len(group_plan['usable']) >= len(group_missing), group_plan
        group_output = root / 'repair-group-output'
        call('repair', group_source, '--group', '--output', group_output)
        assert snapshot(group_output) == {
            path.name: sha(path) for path in data_parts
        }, snapshot(group_output)
        assert snapshot(group_dir) == group_before
        call('test', group_output / data_parts[0].name)
        group_readback = root / 'repair-group-readback'
        group_readback.mkdir()
        group_extract = subprocess.run(
            [rar_path, 'x', '-cfg-', '-@', '-idq', '-o-', '--', str(group_output / data_parts[0].name),
             f'{group_readback}{os.sep}'],
            cwd=root, env=env, input=b'', capture_output=True, timeout=90,
        )
        assert group_extract.returncode == 0, (group_extract.stdout, group_extract.stderr)
        assert inventory(group_readback) == expected, inventory(group_readback)
        proof['categories']['repair_group_with_rev'] = 'passed'

        insufficient_dir = root / 'insufficient-input'
        insufficient_missing = {0, 2, 4}
        copy_group(insufficient_dir, missing=insufficient_missing)
        insufficient_before = snapshot(insufficient_dir)
        insufficient_source = next(insufficient_dir / path.name for i, path in enumerate(data_parts)
                                  if i not in insufficient_missing)
        insufficient_output = root / 'insufficient-output'
        error = rejected('missing_volume', 'repair', insufficient_source, '--group',
                         '--output', insufficient_output)
        assert not insufficient_output.exists() and snapshot(insufficient_dir) == insufficient_before
        proof['categories']['insufficient_material_preserves_originals'] = 'passed'
        proof['details']['insufficient_error'] = error['code']

        sfx_output = root / 'trial.sfx'
        source_before = snapshot(source)
        sfx_error = rejected('unsupported', 'create', sfx_output, source / 'a.bin',
                             '--format', 'rar', '--sfx')
        assert not sfx_output.exists() and snapshot(source) == source_before, sfx_error
        proof['categories']['trial_sfx_refused'] = 'passed'
        proof['details']['sfx_error'] = sfx_error['code']

    print(json.dumps(proof, ensure_ascii=False, sort_keys=True))


if __name__ == '__main__':
    main()
