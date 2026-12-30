"""Verify ZIP descriptors, raw names, comments and multiple successive changes using only synthetic bytes."""
import hashlib, io, json, os, stat, struct, subprocess as sp, sys, tempfile, zipfile
from pathlib import Path as P
if not __debug__:
    raise RuntimeError('assertions required')

class Stream(io.BytesIO):
    def seek(self,*args):
        raise io.UnsupportedOperation


def omit_markers(buf):
    # Reassemble this synthetic, single-volume test file using the 12-byte
    # data descriptor form. Update the matching local offsets and trailer.
    with zipfile.ZipFile(io.BytesIO(buf)) as z:
        entries=z.infolist()
        new=bytearray()
        central=bytearray()
        offset=z.start_dir
        for i,q in enumerate(entries):
            assert q.flag_bits&8
            next_record=entries[i+1].header_offset if i+1<len(entries) else z.start_dir
            assert buf[next_record-16:next_record-12]==b'PK\x07\x08'
            assert buf[offset:offset+4]==b'PK\x01\x02'
            record_len=46+sum(struct.unpack_from('<HHH',buf,offset+28))
            record=bytearray(buf[offset:offset+record_len])
            assert struct.unpack_from('<I',record,42)[0]==q.header_offset
            struct.pack_into('<I',record,42,len(new))
            central.extend(record)
            offset+=record_len
            new.extend(buf[q.header_offset:next_record-16])
            new.extend(buf[next_record-12:next_record])
        end=bytearray(buf[offset:])
        assert end[:4]==b'PK\x05\x06'
        struct.pack_into('<I',end,16,len(new))
        return bytes(new+central+end)


def make(stream, method, comment, legacy):
    writer=Stream() if stream else io.BytesIO()
    with zipfile.ZipFile(writer,'w',allowZip64=False) as z:
        z.comment=(b'<>raw\x00\xff\x01\x02'*7300)[:comment]
        assert len(z.comment)==comment
        for name,content in [('a/doc.txt',b'initial'),('b/doc.txt',b'original'*128),('a/empty/',b''),('a/刷新#%{}.txt',b'no translation'),('a/取消',b'keep me'),('a/other.txt',b'')]:
            info=zipfile.ZipInfo(name,(1999,12,31,23,59,58))
            info.comment=b'\xffbinary\x00comment'+name.encode()
            info.extra=struct.pack('<HHBI',0x5455,5,1,946684798)
            info.external_attr=(0o40750 if info.is_dir() else 0o100640)<<16
            z.writestr(info,content,method if content else zipfile.ZIP_STORED)
    raw=writer.getvalue()
    assert (b'PK\x07\x08' in raw)==bool(stream)
    if stream==2: raw=omit_markers(raw)
    if legacy:
        assert raw.count(b"a/other.txt")==3
        raw=raw.replace(b"a/other.txt",b"a/"+bytes([legacy])+b"ther.txt")
    return raw


def check(buf):
    with zipfile.ZipFile(io.BytesIO(buf)) as z:
        assert z.testzip() is None
        info=z.infolist()
        assert len(set(z.namelist()))==len(info)
        spans={q.filename:buf[q.header_offset:min([i.header_offset for i in info if i.header_offset>q.header_offset]+[z.start_dir])] for q in info}
        return z.comment,{i.filename:(i.date_time,i.external_attr,i.comment,i.extra,i.flag_bits&0x800) for i in info},spans,{i.filename:z.read(i) for i in info}


def exercise(exe):
    summary={'program':hashlib.sha256(exe.read_bytes()).hexdigest(),'success':0,'protected':0,'cases':[]}
    with tempfile.TemporaryDirectory(prefix='zip-verification-') as tmp:
        root=P(tmp)
        env=dict(os.environ,HOME=tmp,XDG_STATE_HOME=str(root/'state'),XDG_RUNTIME_DIR=str(root/'run'),XDG_CONFIG_HOME=str(root/'config'),XDG_CACHE_HOME=str(root/'cache'))
        (root/'run').mkdir(mode=0o700)
        def invoke(*args,expect=None):
            p=sp.run([exe,'update',archive,'--at','a',doc,addition,*args,'--json'],input=b'',cwd=root,env=env,capture_output=True,timeout=20)
            data=json.loads(p.stdout)
            assert not p.stderr and data['schema_version']==1 and data['command']=='update'
            code=(data.get('error') or {}).get('code')
            assert (expect==code) and (p.returncode!=0)==(expect is not None),(p.returncode,code,expect)
        archive=root/'source.zip'
        doc=root/'doc.txt'
        addition=root/'add'
        (addition/'empty').mkdir(parents=True)
        (addition/'text.txt').write_bytes(b'same')
        for streaming,legacy in ((s,b) for s in (0,1,2) for b in (0,0x82,0xe9)):
            for method in (zipfile.ZIP_STORED,zipfile.ZIP_DEFLATED):
                for size in (0,65535):
                    original=make(streaming,method,size,legacy)
                    comment,meta,raw,contents=check(original)
                    archive.write_bytes(original)
                    archive.chmod(0o640)
                    doc.write_bytes(b'first')
                    case=dict(descriptors=["none","with_marker","without_marker"][streaming],non_ascii_byte=legacy or None,method=method,comment=size)
                    if legacy==0x82:
                        listing=sp.run([exe,'list',archive,'--json'],input=b'',cwd=root,env=env,capture_output=True,timeout=12,check=True)
                        assert any('éther.txt' in q['path'] for q in json.loads(listing.stdout)['data']['entries'])
                    invoke('--plan')
                    invoke(expect='conflict')
                    assert archive.read_bytes()==original
                    summary['protected']+=1
                    for n,body in enumerate((b'', b'a'*32769, b'b'*32769, b'')):
                        doc.write_bytes(body)
                        invoke('--replace')
                        assert stat.S_IMODE(archive.stat().st_mode)==0o640
                        c,m,r,d=check(archive.read_bytes())
                        assert c==comment and len(m)==len(meta)+3 and all(m[q]==meta[q] for q in meta)
                        assert all(r[q]==raw[q] for q in meta if q!='a/doc.txt')
                        assert d==dict(contents,**{'a/doc.txt':body,'a/add/':b'','a/add/empty/':b'','a/add/text.txt':b'same'})
                        sp.run(['7z','t','-bd','-y','--',archive],capture_output=True,check=True,timeout=15,input=b'',env=env,cwd=root)
                        summary['success']+=1
                    summary['cases'].append(dict(case,writes=4))
    return summary
if __name__=='__main__':
    data=[exercise(P(x).resolve(strict=True)) for x in sys.argv[1:]]
    print(json.dumps(data,indent=2))
    assert data and all(len(x['cases']) == 36 and x['success'] == 144 and x['protected'] == 36 for x in data)
