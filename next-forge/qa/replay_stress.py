"""Local operation retry race & independent projection checks. No model or network."""
from forge_test import Test,key
from concurrent.futures import ThreadPoolExecutor
import random,sqlite3,json,time,hashlib
def h(t):return hashlib.sha256(t.encode()).hexdigest()
with Test('retry') as t:
    # Held and globally paused. Not even a local Codex subprocess is required.
    t.rpc('pause')
    ops=[key() for _ in range(100)]
    def new(client,i):
        return client.rpc('new',mode='lab',held=True,op=ops[i],prompt='工作 '+str(i))
    assert new(t,0)['status']=='queued'
    time.sleep(.3)
    def exercise(n):
        plan=list(range(100))*25
        random.Random(32037+n).shuffle(plan)
        got={}
        with Test('retry',folder=t.dir) as client:
            for i in plan:
                result=new(client,i)
                assert got.setdefault(i,result)==result
            for i in range(100):
                client.rpc('new',mode='lab',held=True,op=ops[i],prompt='错误参数',fail=True)
        return got
    with ThreadPoolExecutor(4) as pool:
        groups=list(pool.map(exercise,range(4)))
    assert all(g==groups[0] for g in groups)
    assert len({x['id'] for x in groups[0].values()})==len(t.rpc('state')['works'])==100
    for i,row in groups[0].items():
        assert t.rpc('receipt',op=ops[i])==row
        assert t.rpc('acceptance',row['id'],op=ops[i])['phase']=='queued'
    with sqlite3.connect(t.dir/'home/forge.db') as db:
        assert db.execute("select count(*) from events where kind='work.created'").fetchone()[0]==100
        assert db.execute("select count(*) from events where kind='turn.dispatch'").fetchone()[0]==0
    print('PASS 4 concurrent clients, 10000 submissions, 100 distinct immutable receipts, 400 changed payloads rejected, 0 dispatches',flush=True)

with Test('matrix') as t:
    t.rpc('state')
    a=key()
    db=sqlite3.connect(t.dir/'home/forge.db')
    db.execute("insert into works values(?,?,?,?)",(a,'done',1,json.dumps(dict(id=a,rev=1000,mode='lab',status='done',instance=key()))))
    rng=random.Random(178)
    def insert(kind,payload):
        db.execute('insert into events(work,rev,at,kind,body) values(?,?,1,?,?)',(a,rev,kind,json.dumps(payload)))
    def variant(digest,role,i,mode):
        if mode==0:return []
        return [dict(sha256=digest if mode!=1 else h('other'),role=role if mode!=2 else ('developer' if role=='user' else 'user'),item=i+1,part=1)]
    expected={}
    for rev in range(1,1001):
        profile,task,steer=[h(f'{rev}-{x}') for x in [1,2,3]]
        insert('context.prepared',dict(developerSha256=profile,inputSha256=task))
        when=rng.choice([5,10,11])
        insert('control.sending',dict(op=key(),inputSha256=steer,at=when))
        insert('core.request_encoded',dict(source=1,parsed=True,sourceTime=10,transport='http'))
        modes=[rng.randrange(4) for _ in range(3)]
        parts=[]
        for i,(digest,role) in enumerate([(profile,'developer'),(task,'user'),(steer,'user')]):
            parts+=variant(digest,role,i,modes[i])
        insert('core.request_shape',dict(request=1,items=3,previous=None))
        broken=rev%5==0
        cut=rng.randrange(1,len(parts)) if len(parts)>1 else len(parts)
        pages=[(0,parts[:cut])]
        if cut<len(parts):pages.append((cut,parts[cut:]))
        if broken:
            at,last=pages[-1]
            pages[-1]=(at+1,last)
        for offset,entries in pages:
            insert('core.context_index',dict(request=1,offset=offset,total=len(parts),entries=entries))
        expected[rev]=[m==3 and not broken and (i!=2 or when<=10) for i,m in enumerate(modes)]
    db.commit()
    for rev,truth in expected.items():
        v=t.rpc('calls',a,rev=rev)
        got=[bool(x['matches']) for x in v['inputs']]
        assert got==truth,(rev,got,truth)
        assert v['requests'][0]['context']['complete']==(rev%5!=0)
    print('PASS 1000 synthetic revisions, 3000 predicted input checks, wrong role, changed bytes, absent, late, split and broken indexes',flush=True)

