"""Actual private Codex + real PowerShell. Only the Responses service is a local fixture."""
from forge_test import Test,root
from pathlib import Path
import sqlite3,json,hashlib,sys
mode=sys.argv[1]
assert mode in ['burst','quota']
with Test(mode,NEXT_FORGE_LAB_STREAM=mode,NEXT_FORGE_ARCHIVE_MIB='64') as t:
    r=t.rpc
    job=t.lab()
    w=t.wait(job,'done',timeout=130)
    data=r('calls',job,fresh=True)
    assert data['source']['state']=='continuous'
    cmd=next(c for c in data['calls'] if c['tool']=='exec_command')
    audit=cmd['streams'][0]
    assert audit.get('archive') is None and not list((t.dir/'home/work'/job).glob('*.farc'))
    out=cmd['output']
    print('MEASURE',cmd['streamStatus'],audit,'output',out,flush=True)
    assert cmd['streamStatus'] and audit['channel']=='unified' and len(cmd['streams'])==1
    assert not cmd['nonzeroExit']
    count=512 if mode=='burst' else 12288
    line=(b'x' if mode=='burst' else b'q')*8192+b'\r\n'
    oracle=hashlib.sha256(b'FORGE_STREAM_START\r\n')
    for _ in range(count):oracle.update(line)
    oracle.update(b'FORGE_STREAM_END\r\n')
    assert audit['collected']['bytes']==count*len(line)+38
    assert audit['collected']['sha256']==oracle.hexdigest()
    assert audit['collected']==audit['received'] and audit['lagged']==0
    assert audit['closed'] and not audit['lossy']
    assert audit['public_text']==out['receipt']['captured']
    assert out['chunks']==audit['emitted']['chunks'] and out['storedSha256']==audit['public_text']['sha256']
    if mode=='burst':
        assert cmd['streamStatus']=='matched'
        assert audit['collected']['sha256']==audit['emitted']['sha256']
    else:
        assert cmd['needsReview'] and audit['limited'] and audit['emitted']['chunks']==10000
        assert cmd['streamStatus']=='delta_limit'
    db=sqlite3.connect(t.dir/'home/forge.db')
    packed,storage=db.execute('select count(*),sum(length(data)) from output_blocks').fetchone()
    assert packed>0
    seq,block=db.execute('select seq,data from output_blocks order by seq limit 1').fetchone()
    e=r('evidence',job,seq=seq)
    assert len(e['payload']['delta'].encode())>=1536
    assert not r('events',job,after=seq-1,limit=1,compact=True)['events'][0]['data'].get('unavailable')
    db.execute("update output_blocks set data=? where seq=?",(b'bad',seq));db.commit()
    r('evidence',job,seq=seq,fail=True)
    feed=r('events',job,after=seq-1,limit=2)
    assert feed['events'][0]['data']['unavailable'] and feed['cursor']>seq
    v=r('calls',job,fresh=True)
    assert v['unavailableBlocks']==[seq] and v['issues']>0
    db.execute("update output_blocks set data=? where seq=?",(block,seq));db.commit()
    assert r('calls',job)==data
    print('PASS',mode,'packed blocks',packed,'stored payload bytes',storage,'corruption isolated, restoration reverified',flush=True)
    proof=dict(mode=mode,status=cmd['streamStatus'],markers=audit,public=out,packed=packed,storage=storage,source=data['source']['confirmed'])
    (root/f'stream-060-{mode}.json').write_text(json.dumps(proof,indent=2),encoding='utf8')

