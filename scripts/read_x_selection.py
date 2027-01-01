"""Read only verify_dolphin.py's synthetic selection on its private X server."""
import os
import re
import sys
import time
from pathlib import Path
from zipfile import ZipFile

from Xlib import X, display


def selection_server(home, display_name, authority):
    pair = home / 'server-pair'
    if pair.is_symlink():
        raise ValueError('not a private display record')
    name, path, _ = pair.read_text().splitlines()
    cookie = Path(authority).resolve(strict=True)
    if (not re.fullmatch(r':[0-9]+', name) or display_name != name
            or not cookie.is_relative_to(home) or not cookie.is_file()
            or cookie != Path(path).resolve(strict=True)):
        raise ValueError('display or authority differs from the private test server')
    return name


def private_display():
    home = Path.home().resolve(strict=True)
    assert os.environ['TABA_VIRTUAL_KWIN'] == '1'
    assert home.name == 'clients' and home.parent.parent == Path('/tmp')
    assert home.parent.name.startswith('taba-kde.') and not os.getenv('WAYLAND_DISPLAY')
    name = selection_server(home, os.environ['DISPLAY'], os.environ['XAUTHORITY'])
    root, = (home/'run/taba/transfers').glob('send-*/files')
    with ZipFile(home/'work/outer.zip') as z:
        assert len(z.namelist()) in (1024, 8500)
        if dolphin:
            root = home/'to'
        expected = b''.join(((root/name).as_uri() + '\r\n').encode() for name in z.namelist())
    return display.Display(name), expected


def read():
    assert conn.get_selection_owner(clipboard) == owner
    window.convert_selection(clipboard, uri, prop, X.CurrentTime)
    conn.flush()
    event = conn.next_event()
    while event.type != X.SelectionNotify:
        event = conn.next_event()
    assert event.requestor == window and event.target == uri and event.selection == clipboard
    assert event.property == prop
    header = window.get_full_property(prop, X.AnyPropertyType)
    if dolphin and header.property_type == uri:
        assert header.format == 8
        return bytes(header.value)
    assert header.property_type == incr and header.format == 32 and len(header.value) == 1, (conn.get_atom_name(header.property_type), header.format, len(header.value))
    assert header.value[0] <= len(wanted)
    # Each delete acknowledges just our own request, on this private window.
    window.delete_property(prop)
    conn.flush()
    data = bytearray()
    chunks = 0
    while True:
        event = conn.next_event()
        if (event.type != X.PropertyNotify or event.window != window
                or event.state != X.PropertyNewValue or event.atom != prop):
            continue
        block = window.get_full_property(prop, X.AnyPropertyType)
        assert block.format == 8 and block.property_type == uri
        if delayed and block.value and data:
            # A receiver may still be handling the previous block as KWin
            # starts the next pipe read. Exercise both sides of a frame.
            time.sleep((15.6 + ((attempt + chunks) % 7) * .2) / 1000)
        window.delete_property(prop)
        conn.flush()
        if not block.value:
            break
        end = len(data) + len(block.value)
        assert end <= len(wanted), ('overflow', len(data), end, len(wanted))
        if not dolphin:
            assert bytes(block.value) == wanted[len(data):end], ('inexact block', len(data), end)
        data.extend(block.value)
        chunks += 1
    return bytes(data)


if __name__ == '__main__':
    assert sys.argv[1:] in ([], ['--dolphin'], ['--delayed'])
    dolphin = sys.argv[1:] == ['--dolphin']
    delayed = sys.argv[1:] == ['--delayed']
    conn, wanted = private_display()
    clipboard = conn.intern_atom('CLIPBOARD')
    uri = conn.intern_atom('text/uri-list')
    prop = conn.intern_atom('TABA_TEST_TRANSFER')
    incr = conn.intern_atom('INCR')
    owner = conn.get_selection_owner(clipboard)
    assert owner != X.NONE
    try:
        for attempt in range(1 if dolphin else 50):
            # A delayed acknowledgement for an earlier request must never
            # consume a new transfer on the same (window, property) pair.
            window = conn.screen().root.create_window(
                0, 0, 1, 1, 0, 0, X.InputOnly, X.CopyFromParent, event_mask=X.PropertyChangeMask)
            try:
                data = read()
                assert conn.get_selection_owner(clipboard) == owner
                if dolphin:
                    # Dolphin may sort differently. Check every URI.
                    print('Dolphin offered', len(data.splitlines()), 'files', flush=True)
                    assert sorted(data.splitlines()) == sorted(wanted.splitlines())
                else:
                    assert data == wanted
            except AssertionError:
                print('mismatch on clipboard read', attempt+1, flush=True)
                raise
    finally:
        conn.close()
    if not dolphin:
        print('50 exact incremental clipboard reads of', len(wanted), 'bytes', flush=True)
