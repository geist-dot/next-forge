"""Local CLI and SQLite tail benchmark, deterministic inserts into a fresh lab."""
from forge_test import Test,key
import json,time,statistics,sqlite3
with Test("bench") as t:
    t.rpc('state')
    a=key()
    db=sqlite3.connect(t.dir/'home/forge.db')
    w=dict(id=a,rev=1,mode='lab',status='running',instance=key())
    db.execute("insert into works values(?,?,?,?)",(a,'running',1,json.dumps(w)))
    def insert(kind,body):
        db.execute('insert into events(work,rev,at,kind,body) values(?,1,1,?,?)',(a,kind,json.dumps(body)))
    insert('core.dispatched',dict(tool='exec_command',origin='direct',span=1,call='x',source=1,phase='dispatched'))
    size=30000;payload=json.dumps(dict(payload=dict(itemId='x',delta='a'*80)))
    def extend(n):
        db.executemany("insert into events(work,rev,at,kind,body) values(?,1,1,'item/commandExecution/outputDelta',?)",[(a,payload)]*n)
        db.commit()
    extend(size)
    def read(fresh=False):
        before=time.perf_counter_ns()
        v=t.rpc('calls',a,fresh=fresh)
        ms=(time.perf_counter_ns()-before)/1e6
        assert v['calls'][0]['output']['bytes']==size*80
        return ms
    print('cold ms',round(read(),2),flush=True)
    rereads=[read() for _ in range(12)]
    appends=[];full=[]
    for i in range(15):
        extend(20)
        size+=20
        appends.append(read())
        full.append(read(True))
    print('forced rebuild append20 median ms',round(statistics.median(full),2))
    print('repeat median ms',round(statistics.median(rereads),2),'append20 median ms',round(statistics.median(appends),2),'max ms',round(max(appends),2))
    assert t.rpc('calls',a)==t.rpc('calls',a,fresh=True)
    db.execute("update works set status='done',body=? where id=?",(json.dumps({**w,'status':'done'}),a))
    db.commit()
    assert t.rpc('calls',a)['calls'][0]['needsReview']
    assert t.rpc('calls',a)==t.rpc('calls',a,fresh=True)
    print('PASS 30300 deltas, incremental == full rebuild before and after active state transition')

