"""Private Codex, local loopback and real file changes only to a disposable project."""
from forge_test import Test,root,key
from pathlib import Path
import json,time,sqlite3,hashlib,shutil,sys
from concurrent.futures import ThreadPoolExecutor
tag=sys.argv[1]
criteria=['使用回放入口','保留使用者说明']
rules=dict(criteria=criteria,requireEvidence=True,files=[dict(path='checkpoint-1.md',present=True),dict(path='user.md',present=True),dict(path='rogue',present=False)])
with Test('clearance') as t,Test(folder=t.dir) as other:
    r=t.rpc
    for bad in [None,{},dict(criteria=['a','a']),dict(criteria=['a'],files=[dict(path='../x',present=True)])]:
        r('new',mode='lab',prompt='bad',releaseRules=bad,fail=True)
    a=t.lab(releaseRules=rules,changeScope=dict(files=['checkpoint-1.md']),retainRaw=True,archiveMiB=8)
    b=t.lab(releaseRules=dict(criteria=['核对'],files=[dict(path='missing.md',present=True)]))
    follower=t.lab(waitFor=a,waitRev=1)
    q=t.wait(a,'done');q2=t.wait(b,'done')
    assert r('get',follower)['status']=='queued'
    r('accept',b,rev=1,digest=q2['digest'])
    bq=t.wait(b,'review','done')
    assert bq['status']=='review',bq['error']
    failed=r('release_review',b,rev=1,seq=bq['candidate_seq'])
    assert not failed['ready'] and not failed['checks'][0]['pass']
    r('approve_release',b,rev=1,seq=bq['candidate_seq'],op=key(),confirm=True,findings=['ok'],reviewBasis=failed['reviewBasis'],fail=True)
    print('PASS final missing file blocks approval',flush=True)
    base=t.dir/'disposable-user';base.mkdir()
    shutil.copyfile(Path(q['path'])/'BRIEF.md',base/'BRIEF.md')
    (base/'user.md').write_text('用户保留的文字',encoding='utf8')
    def state():return {f.name:f.read_bytes() for f in base.iterdir()}
    original=state()
    db=sqlite3.connect(t.dir/'home/forge.db')
    q.update(mode='copy',project=str(base))
    db.execute('update works set body=? where id=?',(json.dumps(q),a));db.commit()
    proof=r('release_check',a,rev=1)
    assert proof['rulesSha256']
    plan=r('compare',a,rev=1)
    args=dict(rev=1,digest=q['digest'],token=plan['token'])
    r('combine',a,fail=True,**args)
    r('combine',a,evidenceToken=proof['token'],**args)
    s=t.wait(a,'review','done')
    assert s['status']=='review',s['error']
    seq=s['candidate_seq']
    assert r('verify',a,seq=seq)['valid'] and not r('briefing',a)['deliveries']
    r('deploy_preview',a,rev=1,mode='apply',seq=seq,fail=True)
    assert r('get',follower)['status']=='queued'
    def packet(fail=False):return r('release_review',a,rev=1,seq=seq,fail=fail)
    def decision(p):return dict(rev=1,seq=seq,op=key(),confirm=True,reviewBasis=p['reviewBasis'],findings=['核对入口','用户说明保留'])
    p=packet()
    assert p['ready'] and p['evidenceVerified'] and p['combined'] and len(p['checks'])==3
    print('PASS combined candidate checks user-only file and worker output, withheld dependent work',flush=True)
    opts=decision(p)
    for wrong in [dict(seq=seq+1),dict(confirm=False),dict(findings=['ok']),dict(findings=['ok',' ']),dict(reviewBasis='0'*64)]:
        r('approve_release',a,fail=True,**{**opts,**wrong})
    file=Path(s['published'])/'project/checkpoint-1.md';data=file.read_bytes();file.write_bytes(b'changed')
    packet(True);r('approve_release',a,fail=True,**opts)
    file.write_bytes(data)
    n=r('note',a,rev=1,decision=0,body='需要核验演示')
    assert not packet()['ready']
    r('approve_release',a,fail=True,**opts)
    r('decide',a,rev=1,note=n['note'],choice='adopt')
    r('approve_release',a,fail=True,**opts)
    fresh=decision(packet())
    def sign(client):return client.rpc('approve_release',a,**fresh)
    with ThreadPoolExecutor(2) as pool:
        x,y=pool.map(sign,[t,other])
    assert x==y and x['approval']>seq
    t.wait(follower,'running','done')
    print('PASS damaged files, stale basis, missing findings, concurrent replay and dependency',flush=True)
    def app(seq):return dict(mode='apply',rev=1,seq=seq)
    def preview(seq):return r('deploy_preview',a,**app(seq))['token']
    def deploy(seq,token,fail=False):return r('deploy',a,op=key(),confirm=True,token=token,fail=fail,**app(seq))
    one=x['approval'];pre=preview(one)
    n2=other.rpc('note',a,rev=1,decision=1,body='新证据')
    assert r('get',a)['status']=='review' and sign(t)==x
    deploy(one,pre,True)
    assert state()==original
    r('decide',a,rev=1,note=n2['note'],choice='dismiss')
    two=r('approve_release',a,**decision(packet()))['approval']
    assert two>one
    deploy(one,pre,True)
    pre2=preview(two)
    r('withdraw_release',a,rev=1,op=key(),confirm=True,approval=one,reason='旧许可',fail=True)
    r('withdraw_release',a,rev=1,op=key(),confirm=True,approval=two,reason='重新核验')
    deploy(two,pre2,True)
    assert state()==original
    three=r('approve_release',a,**decision(packet()))['approval']
    pre3=preview(three)
    doc=Path(n['path']);original_doc=doc.read_bytes()
    doc.write_bytes(b'changed');deploy(three,pre3,True);doc.write_bytes(original_doc)
    live=deploy(three,pre3)
    assert live['state']=='applied' and state()=={**original,'checkpoint-1.md':data}
    r('note',a,rev=1,decision=1,body='生效后新增意见')
    undo=dict(mode='rollback',rev=1,deployment=live['deployment'])
    token=r('deploy_preview',a,**undo)['token']
    assert r('deploy',a,op=key(),token=token,confirm=True,**undo)['state']=='restored' and state()==original
    r('follow',a,rev=1,confirm=True,prompt='替换条件',releaseRules=rules,fail=True)
    assert db.execute('pragma integrity_check').fetchone()==('ok',)
    events=t.events(a)
    counts={k:sum(e['kind']==k for e in events) for k in ['release.staged','release.combined','release.revoked','deployment.finished']}
    assert list(counts.values())==[1,3,3,2],counts
    t.wait(follower,'done')
    db.close()
    print('PASS new note cancels permission, explicit withdrawal, old approvals cannot return, altered review refused, apply and rollback',counts,flush=True)
    (root/(tag+'.json')).write_text(json.dumps(dict(events=counts,criteria=2,fileRules=3,restored=True,workDependency=True,concurrentReplay=True,
        host=hashlib.sha256((t.dir/'next-forge.exe').read_bytes()).hexdigest(),cli=hashlib.sha256((t.dir/'forge.exe').read_bytes()).hexdigest()),indent=2))
