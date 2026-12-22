"""Private Codex + real Windows commands, fixed local provider. No account usage."""
import base64,hashlib,json,os,sqlite3,sys,time
from pathlib import Path
from forge_test import Test,root
mode=sys.argv[1]
assert mode in ['burst','quota','budget']
style='burst' if mode=='budget' else mode
count=512 if style=='burst' else 12288
size=count*8194+38
budget={'burst':8,'quota':128,'budget':1}[mode]
stored=min(size,budget<<20)
line=(b'x' if style=='burst' else b'q')*8192+b'\r\n'
fixture=b'FORGE_STREAM_START\r\n'+line*count+b'FORGE_STREAM_END\r\n'
assert len(fixture)==size
def sha(x):return hashlib.sha256(x).hexdigest()
with Test('archive-'+mode,NEXT_FORGE_LAB_STREAM=style) as t:
    r=t.rpc
    for kw in [dict(archiveMiB=1),dict(archiveMiB=-1,retainRaw=True),dict(archiveMiB=16385,retainRaw=True)]:
        r('new',mode='lab',prompt='拒绝未确认或越界预算',fail=True,**kw)
    start=time.monotonic()
    w=t.lab(retainRaw=True,archiveMiB=budget)
    state=t.wait(w,'done',timeout=150)
    duration=round((time.monotonic()-start)*1000)
    view=r('calls',w,rev=1,fresh=True)
    cmd=next(c for c in view['calls'] if c['tool']=='exec_command')
    s=cmd['streams'][0]
    print('STATUS',view['source']['state'],s.get('collected'),s.get('archive'),cmd['streamStatus'],flush=True)
    assert view['source']['state']=='continuous'
    assert s['closed'] and s['collected']['bytes']==size and s['collected']['sha256']==sha(fixture)
    assert s['received']==s['collected'] and s['lagged']==0
    receipt=s['archive']
    assert receipt['state']==('sealed' if size==stored else 'budget')
    assert receipt['bytes']==stored and receipt['sha256']==sha(fixture[:stored])
    if mode=='quota':assert s['limited'] and cmd['streamStatus']=='delta_limit'
    if mode=='budget':
        assert cmd['needsReview']
        assert '前缀' in r('release_check',w,rev=1,fail=True)
    else:
        strict=r('release_check',w,rev=1)
        assert strict['streams']==1 and strict['sourceBytes']==size
    seq=s['measured']
    args=dict(seq=seq,rev=1)
    proof=r('archive_verify',w,**args)
    assert proof['complete']==(size==stored) and proof['verified']=='all_stored_bytes'
    def page(at,n=262144,fail=False):
        return r('archive_read',w,**args,offset=at,limit=n,includeRaw=True,fail=fail)
    for off in [0,262137,stored-23,stored]:
        v=page(off,51)
        assert base64.b64decode(v['base64'])==fixture[off:min(stored,off+51)] and v['next']==min(stored,off+51)
    page(stored+1,fail=True);page(-1,fail=True);page(0,0,True);page(0,262145,True)
    r('archive_read',w,**args,fail=True)
    r('archive_verify',w,seq=seq,rev=2,fail=True)
    r('archive_verify',w,seq=seq-1,rev=1,fail=True)
    other=t.lab(held=True)
    r('archive_verify',other,**args,fail=True)
    cursor=0;full=hashlib.sha256();read_start=time.monotonic()
    while cursor<stored:
        value=page(cursor)
        part=base64.b64decode(value['base64'],validate=True)
        assert value['next']==cursor+len(part)>cursor
        full.update(part);cursor=value['next']
        assert value['more']==(cursor<stored)
    read_ms=round((time.monotonic()-read_start)*1000)
    assert full.hexdigest()==receipt['sha256']
    work=t.dir/'home/work'/w
    file=work/(state['instance']+'-'+str(receipt['number'])+'.farc')
    protected=file.read_bytes()
    assert len(protected)==proof['stored'] and b'FORGE_STREAM_END' not in protected
    assert b'FORGE_STREAM_END' not in (work/(state['instance']+'.ndjson')).read_bytes()
    for i in [0,len(protected)-1]:
        changed=bytearray(protected)
        changed[i]^=1
        file.write_bytes(changed)
        r('archive_verify',w,**args,fail=True)
        page(0,fail=True)
        if i==0:assert base64.b64decode(page(stored-12)['base64'])==fixture[stored-12:stored]
    file.write_bytes(protected[:-1])
    r('archive_verify',w,**args,fail=True)
    file.write_bytes(protected)
    assert r('archive_verify',w,**args)==proof
    db=sqlite3.connect(t.dir/'home/forge.db')
    old=db.execute("select body from events where seq=?",(seq,)).fetchone()[0]
    db.execute("update events set body=json_set(body,'$.archive.sha256',?) where seq=?",('0'*64,seq))
    db.commit()
    r('archive_verify',w,**args,fail=True)
    db.execute("update events set body=? where seq=?",(old,seq));db.commit();db.close()
    assert r('archive_verify',w,**args)==proof
    r('follow',w,rev=1,prompt='核对第二轮',held=True)
    assert r('get',w)['schedule']['archiveMiB']==0
    assert r('archive_verify',w,**args)==proof
    assert not list((work/'project').rglob('*.farc'))
    data=dict(mode=mode,mib=budget,sourceBytes=size,sourceSha=sha(fixture),publicBytes=s['public_text']['bytes'],
        publicStatus=cmd['streamStatus'],archive=receipt,runMs=duration,readMs=read_ms,allBytesChecked=True,
        modifiedDataRejected=True,wrongScopeRejected=True,followCleared=True)
    (root/f'capture8-{mode}.json').write_text(json.dumps(data,indent=2))
    print('PASS',mode,cursor,'read ms',read_ms,'source ms',duration,flush=True)

