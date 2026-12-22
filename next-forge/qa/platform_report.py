"""Replay the recorded 0.4 account runs, test delivery in a fresh clone, no account calls."""
from forge_test import Test,root,key
from pathlib import Path
import hashlib,sqlite3,shutil,json,re
d=Path((root/'account4.txt').read_text(encoding='utf-8-sig').splitlines()[0][5:])
assert d.parent.resolve()==(root/'qa-results').resolve() and d.name.startswith('platform-live-')
meta=json.loads((d/'test.json').read_text())
a,b=meta['jobs']
def sha(f):return hashlib.sha256(f.read_bytes()).hexdigest()
def save(file,payload):
    s=json.dumps(payload,ensure_ascii=False,indent=2)
    assert not re.search(r'(?i)(users\\|[a-z]:\\\\|authorization|bearer |sk-|threadid|call_id|password|arguments|prompt|aggregatedoutput)',s)
    assert all(k not in s for k in [meta['challenge'],*meta['labels'],a,b])
    (root/'dist/证据样本'/file).write_text(s,encoding='utf8')
audit=Test("audit")
home=audit.dir/'home'
home.mkdir()
db=sqlite3.connect(home/'forge.db')
src=sqlite3.connect((d/'home/forge.db').as_uri()+'?mode=ro',uri=True)
src.backup(db);src.close()
with audit as t:
    r=t.rpc
    def clone(w):
        src=d/'home/work'/w
        target=home/'work'/w
        target.mkdir(parents=True,exist_ok=True)
        for f in src.iterdir():
            if f.is_file():shutil.copyfile(f,target/f.name)
        for folder in ('project','inbox'):
            if (src/folder).exists():shutil.copytree(src/folder,target/folder)
    r('state')
    summary=[]
    # Use a different QA home for all mutating checks. The recorded source chain stays untouched.
    for w in [a,b]:clone(w)
    for label,w,rev in [('A1',a,1),('B1',b,1),('A2',a,2)]:
        v=r('calls',w,rev=rev)
        assert v==r('calls',w,rev=rev,fresh=True) and v['usage']['aligned']
        op,=db.execute("select id from ops where json_extract(body,'$.id')=? and json_extract(body,'$.rev')=? and json_extract(body,'$.cmd') in ('new','follow')",(w,rev)).fetchone()
        ack=r('acceptance',w,op=op)
        assert ack['acknowledged'] and not ack['recovered'] and ack['outcome']=='done' and ack['current']==(w!=a or rev==2),ack
        assert v['source']['state']=='continuous' and r('reconcile',w,rev=rev)==v['source']
        e=[x for x in t.events(w) if x['rev']==rev]
        def facts(kind):return [x for x in e if x['kind']==kind]
        def single(kind):
            items=facts(kind);assert len(items)==1,kind
            return items[0]
        assert single('process.started')['data']['lab']==False and not facts('request.observed')
        bound=single('thread.bound')['data']
        assert bound['provider']!='fixture' and bound['policy']=='workspaceWrite'
        assert single('work.end')['data']['status']=='done'
        assert len(facts('turn.dispatch'))==1 and len(facts('turn.accepted'))==1
        assert ack['turn']==single('turn.accepted')['data']['turn']
        assert all(q['transport']=='websocket' and q['response']=='completed' for q in v['requests'])
        assert all(i['matches'] for i in v['inputs'])
        assert any('TEST_VERIFIED' in (event['data']['payload'].get('aggregatedOutput') or '') and event['data']['payload'].get('exitCode')==0 for event in facts('item/completed'))
        if rev==2: assert single('context.prepared')['data']['references']==[meta['note']]
        reqs=[dict(number=x['source'],previous=x.get('previousRequest'),items=x['context']['items'],complete=x['context']['complete']) for x in v['requests']]
        summary.append(dict(case=label,model=bound['model'],start=single('process.started')['at'],finish=single('work.end')['at'],
           records=v['source']['confirmed'],checksum=v['source']['lastChecksum'],calls=len(v['calls']),requests=reqs,
           usage=v['usage'],acceptance=ack['milestones'],netChanges=v['round']['changed'],milestones=r('briefing',w,rev=rev)['events']))
        print('PASS',label,'source',v['source']['confirmed'],'calls',len(v['calls']),'requests',len(reqs),'contexts',[[f['state'] for f in x['items']] for x in reqs],flush=True)
    overlap=min(x['finish'] for x in summary[:2])-max(x['start'] for x in summary[:2])
    assert overlap>0
    start=min(x['start'] for x in summary)
    for x in summary:x['start']-=start;x['finish']-=start
    print('PASS overlap ms',overlap)
    def bindings(w,field):return [x['data'][field] for x in t.events(w) if x['kind']=='turn.accepted']
    assert bindings(a,'thread')[0]==bindings(a,'thread')[1]!=bindings(b,'thread')[0]
    assert len(set(bindings(a,'turn')+bindings(b,'turn')))==3
    for i,w in enumerate([a,b]):
        row=r('get',w)
        assert row['status']=='done'
        project=home/'work'/w/'project'
        assert (project/'tag.txt').read_text(encoding='utf-8-sig').strip()==meta['labels'][i]
        assert 'max(' in (project/'choice.py').read_text(encoding='utf8')
        original=t.dir/('left' if i==0 else 'right')
        shutil.copytree(d/original.name,original)
        assert sha(original/'verify.py')==sha(project/'verify.py')
        if i==0:assert (project/'review.txt').read_text(encoding='utf-8-sig').strip()==meta['challenge']
        else:assert not (project/'review.txt').exists()
        row.update(project=str(original),path=str(project))
        db.execute('update works set body=? where id=?',(json.dumps(row),w))
    db.commit();db.close()
    print('PASS same thread, distinct turns, two task-local tags and one review value')
    # Only publishing and verification are allowed in this offline replay.
    assert not r('board')['active'] and not r('board')['queue']
    w=r('get',a)
    before=r('compare',a,rev=2)
    assert before['conflicts']==0 and any(x['path']=='readme.txt' and x['side']=='original' for x in before['changes'])
    left=t.dir/'left'
    (left/'choice.py').write_text('def best(v): return 123  # competing edit\n',encoding='utf8')
    baseline={f.name:sha(f) for f in left.iterdir()}
    conflict=r('compare',a,rev=2)
    assert conflict['conflicts']==1 and 'token' not in conflict
    change=next(c for c in conflict['changes'] if c['path']=='choice.py')
    inspect={k:change[k] for k in ['path','copy','original']}
    preview=r('inspect_change',a,rev=2,**inspect)
    assert '123' in preview['original']['excerpt'] and 'max(' in preview['copy']['excerpt']
    r('inspect_change',a,rev=2,fail=True,**{**inspect,'original':'0'*64})
    r('inspect_change',a,rev=2,fail=True,**{**inspect,'path':'../choice.py'})
    r('inspect_change',a,rev=1,fail=True,**inspect)
    added=next(c for c in conflict['changes'] if c['path']=='review.txt')
    preview=r('inspect_change',a,rev=2,**{k:added[k] for k in ['path','copy','original']})
    assert preview['original']['state']=='absent' and preview['copy']['state']=='text'
    print('PASS focused file review, creation, stale digest, path and revision checks')
    r('combine',a,rev=2,token=before['token'],digest=w['digest'])
    bad=t.wait(a,'done')
    assert bad['error'] and not bad['published']
    print('PASS stale approval rejected and one conflict identified')
    picks={'choice.py':'copy'}
    report=r('compare',a,rev=2,resolutions=picks)
    assert report['conflicts']==0 and report['token']!=before['token']
    r('combine',a,rev=2,token=report['token'],resolutions=picks,digest=w['digest'])
    final=t.wait(a,'released')
    seq=r('briefing',a)['deliveries'][0]['seq']
    assert r('verify',a,seq=seq)['valid']
    r('verify',b,seq=seq,fail=True)
    out=Path(final['published'])/'project'
    assert (out/'readme.txt').read_text()=='concurrent user edit'
    assert sha(out/'choice.py')==sha(Path(w['path'])/'choice.py')
    assert {f.name:sha(f) for f in left.iterdir()}==baseline
    old=(out/'readme.txt').read_bytes()
    (out/'readme.txt').write_text('tampered',encoding='utf8')
    assert not r('verify',a,seq=seq)['valid']
    (out/'readme.txt').write_bytes(old)
    assert r('verify',a,seq=seq)['valid']
    print('PASS revalidated combined delivery, retained edits, unchanged originals, tampering detected')
    # Only the fresh scratch clone is ever eligible for a project write.
    assert Path(r('get',a)['project']).resolve()==left.resolve() and left.is_relative_to(t.dir)
    pre=r('deploy_preview',a,rev=2,mode='apply',seq=seq)
    params=dict(mode='apply',seq=seq,rev=2,token=pre['token'],confirm=True,op=key())
    r('deploy',a,fail=True,**{**params,'token':'0'*64})
    r('deploy',a,fail=True,**{**params,'confirm':False})
    (left/'readme.txt').write_text('a new edit',encoding='utf8')
    r('deploy',a,fail=True,**params)
    (left/'readme.txt').write_bytes(old)
    assert baseline=={f.name:sha(f) for f in left.iterdir()}
    applied=r('deploy',a,**params)
    assert applied['state']=='applied' and r('deploy',a,**params)==applied,applied
    assert {f.name:sha(f) for f in left.iterdir()}=={f.name:sha(f) for f in out.iterdir()}
    assert r('receipt',op=applied['op'])==applied
    print('PASS guarded apply, stale preview, no-confirm, idempotent delivery and exact final tree',flush=True)
    target=applied['deployment']
    undo=r('deploy_preview',a,rev=2,mode='rollback',deployment=target)
    kwargs=dict(mode='rollback',deployment=target,rev=2,token=undo['token'],confirm=True,op=key())
    (left/'readme.txt').write_text('after activation',encoding='utf8')
    r('deploy',a,fail=True,**kwargs)
    assert (left/'readme.txt').read_text()=='after activation'
    (left/'readme.txt').write_bytes(old)
    assert r('deploy',a,**kwargs)['state']=='restored'
    assert {f.name:sha(f) for f in left.iterdir()}==baseline
    print('PASS later user edit protected and original content restored',flush=True)
    # Construct a torn operation at a file boundary in this disposable QA database.
    second=r('deploy',a,**{**params,'op':key()})
    token=second['deployment']
    assert second['state']=='applied'
    with sqlite3.connect(home/'forge.db') as lab:
        lab.execute("update deployments set status='executing' where id=?",(token,))
        entry=json.loads(lab.execute('select entry from deployments where id=?',(token,)).fetchone()[0])
    name=entry['changes'][0]['path']
    assert name=='choice.py'
    (left/name).rename(left/f'.forge-{token}-0-old')
    r('follow',a,rev=2,prompt='blocked',confirm=False,fail=True)
    recovery=r('deploy_preview',a,rev=2,mode='recover',deployment=token)
    assert any(i['path']==name and i['after'] is None for i in recovery['changes'])
    scratch=left/f'.forge-{token}-0-old'
    assert any(i['path']==scratch.name and i['before'] is None for i in recovery['changes'])
    scratch.rename(left/name)
    r('deploy',a,mode='recover',deployment=token,rev=2,op=key(),confirm=True,token=recovery['token'],fail=True)
    assert (left/name).exists()
    (left/name).rename(scratch)
    print('PASS recovery anchored to actual missing file and scratch version')
    healed=r('deploy',a,mode='recover',deployment=token,rev=2,op=key(),confirm=True,token=recovery['token'])
    assert healed['state']=='restored' and {f.name:sha(f) for f in left.iterdir()}==baseline
    assert [x['state'] for x in r('deployments',a)]==['restored','restored']
    print('PASS simulated interrupted file move recovered without overwriting unrelated bytes',flush=True)
    with sqlite3.connect(home/'forge.db') as db:
        row=r('get',a);row['rev']=3
        db.execute('update works set body=? where id=?',(json.dumps(row),a))
    assert r('deploy',a,**params)==applied and {f.name:sha(f) for f in left.iterdir()}==baseline
    print('PASS repeated operation returns original receipt after revision advanced, no reactivation')
    findings=dict(runs=summary,overlapMs=overlap,concurrentEdit='readme.txt',conflict='choice.py',
        delivery=dict(sha256=report['digest'],files=report['changes'],rechecked=True))
    save('平台实测.json',findings)

