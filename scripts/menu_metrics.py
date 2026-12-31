"""Measure listing and menu actions on a Linux release test executable.

The timing pass is untraced. One extra round attributes synthetic source stat
calls by task ID. Only aggregate measurements and the binary hash are printed.
"""
import argparse
from collections import Counter
import hashlib
import json
import math
import os
from pathlib import Path
import re
import subprocess
import tempfile

SIZES = (1, 1000, 10000, 100000)
TIMES = ('list', 'select_all', 'context', 'feedback', 'validation', 'cancel')
FIELDS = (*TIMES, 'command_tick', 'rss_kib', 'event_tick', 'peak_kib')
ROOT = Path(__file__).resolve().parents[1]


def run(exe, rounds, prefix=()):
    p = subprocess.run([*prefix, exe, 'tests::measure_listing_and_menu', '--exact', '--ignored', '--nocapture'],
                       env=dict(os.environ, TABA_BENCH_ROUNDS=str(rounds)), cwd=ROOT/'crates/taba-classic',
                       text=True, stdout=subprocess.PIPE, check=True, timeout=max(180, rounds*60))
    stats = {n: [] for n in SIZES}
    for line in p.stdout.splitlines():
        if line.startswith('METRIC '):
            n, index, *values = map(int, line.split()[1:])
            assert index == len(stats[n])
            stats[n].append(dict(zip(FIELDS, values, strict=True)))
    assert all(len(rows) == rounds for rows in stats.values())
    [tid] = re.findall(r'^MENU_CONTROLLER (\d+)$', p.stdout, re.M)
    return stats, int(tid)


def count_io(exe):
    # The navigation reader uses a directory FD. Preflight and the synchronous
    # baseline use absolute names. Each new listing starts on a fresh reader.
    with tempfile.TemporaryDirectory(prefix='taba-stat-') as temp:
        trace = Path(temp)/'attributes'
        _, main = run(exe, 1, ['strace', '-qq', '-f', '-s', '512', '-e', 'trace=statx,newfstatat',
                               '-o', trace])
        result = {}
        reader = None
        pattern = re.compile(rb'(\d+)\s+(?:statx|newfstatat)\(([^,]+), "[^"]*synthetic-\d{6}"')
        with trace.open('rb') as lines:
            for line in lines:
                if b'synthetic-' not in line:
                    continue
                match = pattern.match(line)
                assert match, 'Unrecognized stat call'
                tid, fd = int(match[1]), match[2]
                if fd.isdigit():
                    if reader != tid:
                        reader = tid
                        group = Counter(listing=0, controller=0, workers=0)
                        result[SIZES[len(result)]] = group
                    assert tid != main
                    group['listing'] += 1
                else:
                    assert fd == b'AT_FDCWD'
                    group['controller' if tid == main else 'workers'] += 1
    assert len(result) == len(SIZES)
    for n, stats in result.items():
        assert stats['listing'] == n and n <= stats['controller'] + stats['workers'] <= 2*n
    return result


def summarize(rows):
    def sample(k, p):
        # Nearest rank, in ms. Exclude the sleeping intervals from event ticks.
        return sorted(row[k] for row in rows)[math.ceil(len(rows)*p/100)-1] / 1000
    return dict(ms={k: [sample(k, 50), sample(k, 95)] for k in TIMES},
                max_event_ms=sample('event_tick', 100), max_command_ms=sample('command_tick', 100),
                rss_kib=max(row['rss_kib'] for row in rows), peak_kib=max(row['peak_kib'] for row in rows))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('executable', type=Path)
    parser.add_argument('--rounds', type=int, default=20)
    parser.add_argument('--require-responsive', action='store_true')
    args = parser.parse_args()
    if not __debug__ or args.rounds < 1:
        parser.error('Assertions and a positive number of rounds are required')
    binary = args.executable.resolve(strict=True)
    stats, _ = run(binary, args.rounds)
    io = count_io(binary)
    data = {n: dict(**summarize(rows), stat=io[n]) for n, rows in stats.items()}
    print(json.dumps(dict(sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                          rounds=args.rounds, percentiles=[50, 95], sizes=data), indent=2))
    if args.require_responsive:
        for row in data.values():
            assert row['stat']['controller'] == 0
            assert max(row['ms'][key][1] for key in ('context', 'feedback')) <= 100
