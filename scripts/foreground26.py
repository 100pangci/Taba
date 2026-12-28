"""前台任务的独立磁盘、进程观察器。"""
import hashlib
import json
from pathlib import Path
import random
import time
import zipfile


class Foreground:
    def __init__(self, work, out):
        self.work = work
        self.out = out
        self.source = work / 'payload.bin'
        self.archive = work / 'payload.zip'
        rng = random.Random(2613)
        with self.source.open('xb') as stream:
            for _ in range(128):
                stream.write(rng.randbytes(1024 * 1024))
        self.digest = self.hash(self.source)
        self.samples = {}

    @staticmethod
    def hash(path):
        with path.open('rb') as stream:
            return hashlib.file_digest(stream, 'sha256').hexdigest()

    def observe(self, pid, stage):
        def sample():
            io = dict(line.split(': ') for line in Path(f'/proc/{pid}/io').read_text().splitlines())
            return [int(io['write_bytes']), sum(f.stat().st_size for f in self.work.rglob('*') if f.is_file() and f != self.source)]
        readings = []
        for _ in range(5):
            readings.append(sample())
            time.sleep(.2)
        self.samples[stage] = readings
        if any(row != readings[0] for row in readings) or not readings[0][1]:
            raise RuntimeError('暂停时暂存或写入仍变化，或未开始写入', readings)

    def cancelled(self):
        if set(self.work.iterdir()) != {self.source} or self.hash(self.source) != self.digest:
            raise RuntimeError('取消后有残件或来源改变')

    def created(self):
        with zipfile.ZipFile(self.archive) as archive:
            if archive.namelist() != ['payload.bin']:
                raise RuntimeError('建包范围不符')
            with archive.open('payload.bin') as stream:
                if hashlib.file_digest(stream, 'sha256').hexdigest() != self.digest:
                    raise RuntimeError('ZIP 内容不符')
        self.archive_hash = self.hash(self.archive)

    def delivered(self):
        files = {f.relative_to(self.work).as_posix(): self.hash(f) for f in self.work.rglob('*') if f.is_file()}
        if files != {'payload.bin': self.digest, 'payload.zip': self.archive_hash, 'payload/payload.bin': self.digest}:
            raise RuntimeError('交付清单不符')
        (self.out / 'foreground.json').write_text(json.dumps(dict(files=files, samples=self.samples)))
        return ['front_create', 'front_test', 'front_extract', 'front_pause', 'front_resume', 'front_cancel', 'front_return', 'front_stopped', 'front_delivery']
