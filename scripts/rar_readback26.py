"""从系统 RAR 独立读回界面创建的加密样本。口令仅通过匿名管道输入。"""
import subprocess


def verify(folder, dest, payload, secret, headers):
    parts = sorted(folder.glob('*.rar'))
    if len(parts) != (2 if headers else 1):
        raise RuntimeError('加密 RAR 卷数异常')
    dest.mkdir()

    def read(verb, value=None):
        proc = subprocess.run(
            ['rar', verb, '-cfg-', '-p-' if value is None else '-p', '--', parts[0]],
            input=b'' if value is None else (value + '\n').encode(),
            cwd=dest, capture_output=True, timeout=35,
        )
        if secret.encode() in proc.stdout + proc.stderr:
            raise RuntimeError('独立读回泄露口令')
        return proc

    listing = read('lb')
    if headers:
        if not listing.returncode or b'data.bin' in listing.stdout:
            raise RuntimeError('未授权仍可读取文件名')
    elif listing.returncode or listing.stdout.strip() != b'data.bin':
        raise RuntimeError('仅加密内容时无法列出文件名')
    if read('t', 'wrong').returncode != 11:
        raise RuntimeError('未收到 RAR 错误口令退出码')
    if read('x', secret).returncode or (dest / 'data.bin').read_bytes() != payload:
        raise RuntimeError('独立解密内容不符')
    return parts
