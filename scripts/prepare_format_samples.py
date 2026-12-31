"""Prepare the read-only corpus in a NEW private directory outside the repository.
The --member-policies subset uses only curl. The full suite requires pycdlib 1.14, xorriso, cpio, wimlib-imagex 1.14, curl and 7z.
Never execute, install or load a library from the corpus.
"""
import argparse
import binascii
import hashlib
import os
from pathlib import Path
import subprocess as sp
import tempfile


SOURCES = {
    'installer.msi': (
        'c5711d46dc6928df975a829100370d903f023ecb44328d06e01c293527452ab8',
        'https://www.python.org/ftp/python/3.13.2/amd64/core.msi',
    ),
    'linux.deb': (
        '2e6e2f1a0007dc43bc91c273fd36e91e40a4f1c2765a03eca68b70a42103878a',
        'https://deb.debian.org/debian/pool/main/h/hello/hello_2.10-3_amd64.deb',
    ),
    'library.jar': (
        '8e495b634469d64fb8acfa3495a065cbacc8a0fff55ce1e31007be4c16dc57d3',
        'https://repo.maven.apache.org/maven2/junit/junit/4.13.2/junit-4.13.2.jar',
    ),
    'installer-nsis.exe': (
        '595c75a188fad1b7b3f6f4372a796d1fee9c3799d065bf0888bbc4efff4c1173',
        'https://github.com/notepad-plus-plus/notepad-plus-plus/releases/download/v8.7.5/npp.8.7.5.Installer.x64.exe',
    ),
    'installer-sfx.exe': (
        '9b697f65ecc2d9b0152f5ee96d72dde522a7827690349d9307935dacf40f42ec',
        'https://github.com/ip7z/7zip/releases/download/26.06/7z2606-x64.exe',
    ),
    'print0.cab': (
        '7d92ca3c478f78029233162daee9bf34884501b9965991c3e13d591a68e42d05',
        'https://catalog.s.download.windowsupdate.com/msdownload/update/driver/drvs/2012/12/20522205_dd3e171673a47d0526f2dc85898a56938f8f839e.cab',
    ),
    'print1.cab': (
        '10c78d40a83ba56a1711bec10f5e64f7c597dffeffe5c892dabd367e3a2139f4',
        'https://catalog.s.download.windowsupdate.com/d/msdownload/update/driver/drvs/2024/04/70e4ddae-f460-45c3-8e14-123efea296e8_d5b163aa24b6ea2ad2fe5aad67a08dd8a75f5441.cab',
    ),
    '7z920.exe': (
        '1e2f2a8fb52d3972b9b65b8ad1bebb66965c47a2994f89b3d652c31e6f6e4c3c',
        'https://www.7-zip.org/a/7z920.exe',
    ),
    'android.apk': (
        'f40af631a7bdc0a1aaa9ab9fbae75e2e28357bc6b7b17d72b5ce86e75a41d556',
        'https://raw.githubusercontent.com/androguard/androguard/581f7a3251545a97f66ee92b674dd810ee380a00/tests/data/APK/TestActivity_signed_both.apk',
    ),
    'lh5.lzh': (
        '7f10d0be69536733217e984e4ff81d8980f2df06822581d7c006257bfad34851',
        'https://raw.githubusercontent.com/fragglet/lhasa/75ed83559f23e9538e0045c62f53f77ab03d03d6/test/archives/lha213/lh5.lzh',
    ),
    'Arj.method1.arj': (
        'e03245d52f9c2e886364d957f33454d3c7cfa5c629975353f1b9044b0a64eaa8',
        'https://raw.githubusercontent.com/adamhathcock/sharpcompress/f9ef4fec29c78b15296c29ccfc6418c23ea61457/tests/TestArchives/Archives/Arj.method1.arj',
    ),
    'Arj.store.arj': (
        'c939ac27b7516af2403a33dc699ed91337ed7c5087930906be424e538b567e6c',
        'https://raw.githubusercontent.com/adamhathcock/sharpcompress/f9ef4fec29c78b15296c29ccfc6418c23ea61457/tests/TestArchives/Archives/Arj.store.arj',
    ),
    '7Zip.LZMA2.exe': (
        'ba7d91c80ca0228999c578a2626a177fe37603ee38d845f02e8657ceb5830822',
        'https://raw.githubusercontent.com/adamhathcock/sharpcompress/f9ef4fec29c78b15296c29ccfc6418c23ea61457/tests/TestArchives/Archives/7Zip.LZMA2.exe',
    ),
    'cab_2.cab': (
        'c1a19b9c5f0d185079292ebb7ac0378e773d5ffd92e3b118c111178200064d85',
        'https://raw.githubusercontent.com/libarchive/libarchive/2d3a853910193791ca11e71784542603e17f4924/libarchive/test/test_read_format_cab_2.cab.uu',
    ),
    'lha_lh7.lzh': (
        'c3aa72e18b294c271737803cedf889f289c4f215d16a192044525d930b045cb6',
        'https://raw.githubusercontent.com/libarchive/libarchive/2d3a853910193791ca11e71784542603e17f4924/libarchive/test/test_read_format_lha_lh7.lzh.uu',
    ),
    'cpio_svr4_gzip_rpm.rpm': (
        'dcc4f3ab933335bf3822d94079fdf4f0b7ac4c65773ca8e9a973a1cec7c553d6',
        'https://raw.githubusercontent.com/libarchive/libarchive/2d3a853910193791ca11e71784542603e17f4924/libarchive/test/test_read_format_cpio_svr4_gzip_rpm.rpm.uu',
    ),
}


def prepare(dest, local, policies=False):
    dest.mkdir(mode=0o700)
    for name, (expected, url) in SOURCES.items():
        if policies and name not in {"installer-nsis.exe", "lha_lh7.lzh"}:
            continue
        if local:
            data = (local / name).read_bytes()
        else:
            data = sp.check_output(['curl', '--disable', '--proto', '=https', '--proto-redir',
                                    '=https', '-fsSL', '--max-time', '600', '--max-filesize',
                                    '64000000', '--retry', '2', url], timeout=1850)
            if url.endswith('.uu'):
                lines = data.splitlines()
                start = next(i for i, l in enumerate(lines) if l.startswith(b'begin '))
                data = b''.join(binascii.a2b_uu(l) for l in lines[start + 1:lines.index(b'end', start)])
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f'digest mismatch for {name}')
        (dest / name).write_bytes(data)
    if policies:
        return
    help_file = sp.check_output(['7z', 'x', '-so', '-spd', '--', dest / 'installer-sfx.exe',
                                 '7-zip.chm'], timeout=30)
    assert hashlib.sha256(help_file).hexdigest() == 'ead6f6a6b36c7bc39563d9eec1ea76f08c03c3e654e41c5e8804cbda35253b95'
    (dest / 'help.chm').write_bytes(help_file)
    images(dest)


def images(dest):
    import pycdlib
    with tempfile.TemporaryDirectory() as d:
        folder = Path(d)
        files = ['driver.cat', 'driver.inf', 'notice.txt']
        for i, name in enumerate(files):
            (folder / name).write_bytes((bytes([i]) + b'data ') * 6001)

        def cmd(*args):
            sp.run(args, check=True, cwd=d, input=b'', stdout=sp.DEVNULL)

        cmd('xorriso', '-as', 'mkisofs', '-quiet', '-J', '-o', dest / 'sample.iso', folder)
        with (dest / 'sample.cpio').open('wb') as f:
            sp.run(['cpio', '-o', '-H', 'newc'], cwd=d,
                   input='\n'.join(files).encode() + b'\n', stdout=f, check=True)
        cmd('wimlib-imagex', 'capture', folder, dest / 'sample.wim', 'Example',
            '--compress=LZX', '--threads=1')
        cmd('wimlib-imagex', 'capture', folder, dest / 'sample.esd', 'Example',
            '--solid', '--compress=LZMS', '--threads=1')
        iso = pycdlib.PyCdlib()
        iso.new(udf='2.60')
        for name in files:
            iso.add_file(str(folder / name), iso_path='/' + name.upper() + ';1', udf_path='/' + name)
        iso.write(str(dest / 'sample.udf'))
        iso.close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('destination', type=Path)
    parser.add_argument('--local', type=Path, help='Use pre-downloaded, decoded fixtures instead of HTTPS')
    parser.add_argument("--member-policies", action="store_true", help="Only prepare verified NSIS and LZH member-policy samples")
    args = parser.parse_args()
    os.umask(0o077)
    prepare(args.destination.absolute(), args.local, args.member_policies)
