"""Restore 100 new data roots from two actual lab journals. Vary durable prefix. No new dispatch."""
import sqlite3,time,subprocess,shutil,json,math
from pathlib import Path
from forge_test import Test,root,scratch,key
fixture=Path((root/'verify-scope8.txt').read_text(encoding='utf-8-sig').splitlines()[0][5:])
assert fixture.name.startswith('scope-') and fixture.parent.resolve()==scratch.resolve()
src=fixture/'home'
source=sqlite3.connect((src/'forge.db').as_uri()+'?mode=ro',uri=True)
works=[json.loads(b) for b, in source.execute("SELECT body FROM works WHERE status='done' AND json_extract(body,'$.rev')=1 AND json_extract(body,'$.mode')='lab'")]
assert len(works)==2
out=Test('restart-matrix')
times=[];gaps=[]
for index in range(108):
    old=works[index%2];wid=old['id']
    home=out.dir/('run-'+str(index));home.mkdir()
    out.env['NEXT_FORGE_HOME']=str(home)
    wdir=home/'work'/wid;wdir.mkdir(parents=True)
    ref=src/'work'/wid
    for name in ('base.json','start-1.json'):shutil.copyfile(ref/name,wdir/name)
    shutil.copytree(ref/'project',wdir/'project')
    name=old['instance']+'.ndjson'
    data=(ref/name).read_bytes()
    count=len(data.splitlines())
    assert data.endswith(b'\n')
    broken=index>=100
    (wdir/name).write_bytes(data[:-7] if broken else data)
    with out as t:
        r=t.rpc;r('state')
        db=sqlite3.connect(home/'forge.db')
        obj=dict(old,path=str(wdir/'project'),status='running',digest='',published='',error='')
        db.execute('insert into works values(?,?,?,?)',(wid,'running',1,json.dumps(obj)))
        for row in source.execute("select work,rev,at,kind,body from events where work=? and kind in ('process.started','turn.accepted','scope.bound','turn.dispatch') order by seq",(wid,)):
            db.execute("insert into events(work,rev,at,kind,body) values(?,?,?,?,?)",row)
        prefix=(index//2)%(count-1)
        for n,h,at,kind,body in source.execute("select f.n,f.checksum,e.at,e.kind,e.body from core_feed f join events e on e.seq=f.event where f.instance=? and f.n<=? order by f.n",(old['instance'],prefix)):
            seq=db.execute('insert into events(work,rev,at,kind,body) values(?,1,?,?,?)',(wid,at,kind,body)).lastrowid
            db.execute('insert into core_feed values(?,?,?,?)',(old['instance'],n,h,seq))
        db.commit()
        start=time.monotonic_ns()
        p=subprocess.Popen([out.dir/'next-forge.exe','--engine'],env=out.env,cwd=out.dir,creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            while r('get',wid)['status']!='unknown':
                assert p.poll() is None and time.monotonic_ns()-start<20000000000
                time.sleep(.01)
            v=r('calls',wid,fresh=True)
            state=v['source']
            ms=(time.monotonic_ns()-start)//1000000
            assert state['state']==('gap' if broken else 'continuous') and state['confirmed']==count-int(broken),state
            (gaps if broken else times).append(ms)
            assert db.execute("select count(*) from events where kind='turn.dispatch'").fetchone()==(1,)
            assert db.execute("select count(*) from core_feed").fetchone()==(count-int(broken),)
            assert r('get',wid)['digest']==old['digest']
        finally:
            if p.poll() is None:p.terminate()
            p.wait(timeout=10)
            db.close()
    if index%20==19:print('checked',index+1,flush=True)
source.close()
t=sorted(times)
report=dict(samples=len(times),uniqueSources=len(works),visibleMs=times,p50=t[49],p95=t[94],p99=t[98],max=t[-1],
            within5s=sum(x<=5000 for x in times),truncatedTailGapMs=gaps)
(root/'matrix8.json').write_text(json.dumps(report,indent=2))
assert report['within5s']>=99 and len(gaps)==8
print('PASS',len(times),len(gaps),t[49],t[94],t[98],max(t),flush=True)
