"""A rejected association must not execute or publish a plaintext checkout."""
import importlib.util
from pathlib import Path
import sys
import zipfile

spec = importlib.util.spec_from_file_location('desktop_linux', Path(__file__).with_name('desktop_linux.py'))
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


def refused():
    offset = t.trace.stat().st_size
    t.key('Return')
    t.frame('busy=false', 'depth=1', offset=offset)
    t.frame('Ok@', kind='layout', offset=offset)
    assert t.app.poll() is None and not marker.exists()
    copies = list((t.home/'state/taba/edits').glob('doc-*'))
    print('rejected in', t.backend, 'copies remaining', len(copies), flush=True)
    assert not copies, 'handler rejection left a persistent private document'
    assert not list((t.home/'state/taba/edits').glob('.taba-*'))


with lab.Desktop(*sys.argv[1:]) as t:
    apps = t.home/'data/applications'
    apps.mkdir()
    marker = t.home/'called'
    # An unrelated desktop entry in this private profile only. It is
    # deliberately not on Taba's document-handler list.
    (apps/'other.desktop').write_text(
        '[Desktop Entry]\nType=Application\nName=Other\nMimeType=text/plain;\n'
        'Exec=/usr/bin/touch ' + str(marker) + '\n')
    (t.home/'config/mimeapps.list').write_text('[Default Applications]\ntext/plain=other.desktop;\n')
    assert t.run('/usr/bin/gio', 'mime', 'text/plain').splitlines()[0].endswith(b'other.desktop')
    source = t.work/'test.zip'
    with zipfile.ZipFile(source, 'w') as f:
        f.writestr('doc.txt', b'fixture')
    before = source.read_bytes()
    t.launch()
    t.key('Home', 'Down', 'Return')
    t.frame('rows=1 ', kind='layout')
    t.key('Home', 'Down')
    refused()
    t.key('Escape', 'Alt_L+w')
    t.frame('field=program')
    t.key(*'other')
    refused()
    assert source.read_bytes() == before
    t.key('Escape')
    t.frame('depth=0')
    t.quit()
