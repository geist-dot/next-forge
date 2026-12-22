"""200 paired ledger fixtures. Exercise real clients. No semantic labels are inferred."""
from forge_test import Test,root,key
import sqlite3,json,random,time
from pathlib import Path
with Test('review-pairs') as a, Test(folder=a.dir) as b:
    a.rpc('state')
    db=sqlite3.connect(a.dir/'home/forge.db')
    # No engine or model is started. A fixture supplies only the initial work records.
    rng=random.Random(20261215)
    cases=[]
    for i in range(200):
        pair=[]
        plan=f"演示精彩对局 {i}，查证联机挂起是否必要。"
        for j in range(2):
            w=dict(id=key(),mode='lab',status='running',rev=1,thread=key(),turn=key(),decision=0,plan=plan,instance=key())
            db.execute("insert into works values(?,?,1,?)",(w['id'],w['status'],json.dumps(w)))
            pair.append(w)
        rng.shuffle(pair)
        cases.append((pair,i%4))
    db.commit()
    first=second=stable=wrong=expired=0
    start=time.monotonic()
    for (control,changed),variant in cases:
        left,right=control['id'],changed['id']
        x,y=[a.rpc('get',w) for w in [left,right]]
        assert x['reviewToken']!=y['reviewToken']
        assert x['reviewToken']==b.rpc('briefing',left)['reviewToken']
        def submit(work,snapshot,fail=False):
            return a.rpc('note',work,rev=1,decision=0,reviewToken=snapshot['reviewToken'],
                         source='复审',body='请以需求为准，核查桌面演示的前提。',fail=fail)
        submit(right,x,True);wrong+=1
        good=submit(left,x)
        pre=submit(right,y)
        if variant==0: # Incoming steering. Plan text and turn unchanged.
            b.rpc('steer',right,rev=1,turn=y['turn'],prompt='新增需求，先核对演示。')
        elif variant==1: # A cancellation wins before the advisor writes.
            b.rpc('cancel',right,rev=1)
            b.rpc('steer',right,rev=1,turn=y['turn'],prompt='不得发送',fail=True)
        elif variant==2: # Changed decision.
            other=submit(right,y)
            b.rpc('decide',right,rev=1,note=other['note'],choice='adopt')
        else: # ABA. Replay the same plan after a different plan was published.
            for epoch,text in [(1,'误将联机挂起列为演示前提'),(2,y['plan'])]:
                db.execute("update works set body=json_set(body,'$.review_epoch',?,'$.plan',?) where id=?",(epoch,text,right))
            db.commit()
        submit(right,y,True);first+=1
        b.rpc('decide',right,rev=1,note=pre['note'],choice='adopt',deliver=True,turn=y['turn'],fail=True)
        assert any(z['note']==pre['note'] and not z['current'] for z in a.rpc('notes',right));second+=1
        assert Path(pre['path']).exists()
        fresh=a.rpc('get',right)
        assert fresh['reviewToken']!=y['reviewToken']
        if variant==1:
            k=submit(right,fresh)
            b.rpc('decide',right,rev=1,note=k['note'],choice='adopt',deliver=True,turn=y['turn'],fail=True);expired+=1
        op=key()
        opts=dict(rev=1,note=good['note'],choice='adopt',deliver=True,turn=x['turn'],op=op)
        assert a.rpc('decide',left,**opts)==b.rpc('decide',left,**opts)
        stable+=1
    delivered=db.execute("select c.work,count(*) from document_commands d join commands c on d.op=c.op group by c.work").fetchall()
    assert dict(delivered)=={x['id']:1 for (x,_),_ in cases}
    assert db.execute('pragma integrity_check').fetchone()==('ok',)
    db.close()
    result=dict(pairs=len(cases),staleSubmissionRejected=first,staleAdoptionRejected=second,crossWorkRejected=wrong,
                freshAfterCancelBlocked=expired,unchangedQueuedOnce=stable,elapsedMs=round((time.monotonic()-start)*1000))
    (root/'review8.json').write_text(json.dumps(result,indent=2))
    print('PASS',result,flush=True)

