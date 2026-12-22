"""Offline audit of four actual isolated workers using a SQLite backup. No model call."""
from forge_test import Test,root
from pathlib import Path
from collections import Counter
import sqlite3,json,hashlib,shutil
d=Path((root/'engineer6.txt').read_text(encoding='utf-8-sig').splitlines()[0][5:])
assert d.parent.resolve()==(root/'qa-results').resolve() and d.name.startswith('engineering-')
roster=json.loads((d/'roster.json').read_text())
assert [x['name'] for x in roster]==['admission','request','tools','delivery']
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def hashes(p):
    return {x.relative_to(p).as_posix():sha(x) for x in p.rglob('*') if x.is_file()}
initial=hashes(d/'input')
audit=Test('parallel-replay')
home=audit.dir/'home';home.mkdir()
target=sqlite3.connect(home/'forge.db')
src=sqlite3.connect((d/'home/forge.db').as_uri()+'?mode=ro',uri=True)
src.backup(target)
src.close();target.close()
summary=[];threads=set()
with audit as t:
    for x in roster:
        w=x['work'];name=x['name'];path=x['path']
        assert initial[path]==x['base']
        source=d/'home/work'/w
        diff=hashes(source/'project')
        changes=sorted(k for k in initial.keys()|diff.keys() if initial.get(k)!=diff.get(k))
        assert changes==sorted([path]+([] if name=='delivery' else ['REVIEW.md'])),(name,changes)
        folder=home/'work'/w;folder.mkdir(parents=True)
        for f in source.iterdir():
            if f.is_file():shutil.copyfile(f,folder/f.name)
        r=t.rpc
        v=r('calls',w,fresh=True)
        assert v==r('calls',w)
        assert r('reconcile',w,rev=1)==v['source']
        rec=r('get',w)
        assert rec['thread'] and rec['thread'] not in threads
        threads.add(rec['thread'])
        assert rec['status']==('unknown' if name=='delivery' else 'done')
        assert v['source']['state']==('partial' if name=='delivery' else 'continuous')
        events=t.events(w)
        def facts(k):return [e for e in events if e['kind']==k]
        def one(k):
            events=facts(k)
            assert len(events)==1,(k,len(events))
            return events[0]
        begin=one('process.started')
        assert not begin['data']['lab'] and not facts('request.observed')
        bound=one('thread.bound')['data']
        assert bound['provider']!='fixture' and bound['policy']=='workspaceWrite'
        assert len(facts('turn.dispatch'))==len(facts('turn.accepted'))==1
        assert not facts('deployment.started') and not facts('release.combined')
        assert len(facts('guard.decision'))==len(facts('core.tool_decision'))==len(v['calls'])
        assert all(c['gate'] is not None for c in v['calls'])
        if name=='delivery':assert facts('process.limit')
        req=v['requests']
        assert all(q['transport']!='fixture' for q in req)
        review=Counter()
        for c in v['calls']:
            if not c['needsReview']:continue
            marker=c.get('streamStatus')
            flag=('nonzeroExit' if c['nonzeroExit'] else 'idConflict' if c['ambiguous'] else
                  'failedPatch' if any(p.get('ok')==False or p.get('exact')==False for p in c['patch']) else
                  marker if marker not in (None,'pending','matched','redacted') else
                  'missingOutcome' if c['outcome'] is None else 'toolFailure')
            review[flag]+=1
        print(name,dict(review))
        measurements=[e['data'] for e in facts('core.stream_measured')]
        summary.append(dict(reviewReasons=dict(review),streams=len(measurements),reconciled=True,
            missedBytes=sum(m['collected']['bytes']-m['received']['bytes'] for m in measurements),
            laggedStreams=sum(m['lagged']>0 for m in measurements),area=name,status=rec['status'],source=v['source']['state'],records=v['source']['confirmed'],
            model=bound['model'],start=begin['at'],end=events[-1]['at'],requests=len(req),completeIndex=sum(q['context']['complete'] for q in req),
            completed=sum(q.get('response')=='completed' for q in req),reviewRequests=sum(q['needsReview'] for q in req),
            contextStates={s:sum(i['state']==s for q in req for i in q['context']['items']) for s in ['encoded','referenced','unknown','role_mismatch','pending','not_found']},
            calls=len(v['calls']),gateDecisions=len(facts('core.tool_decision')),reviewCalls=sum(c['needsReview'] for c in v['calls']),
            originalUnchanged=sha(d/'input'/path)==x['base'],returnedReview='REVIEW.md' in changes,usage=v['usage']))
        z=summary[-1]
        print('PASS',name,z['source'],z['requests'],z['completeIndex'],z['calls'],z['contextStates'],z['usage']['aligned'],flush=True)
start=min(x['start'] for x in summary)
for x in summary:
    x['start']-=start;x['end']-=start
overlap=min(x['end'] for x in summary)-max(x['start'] for x in summary)
assert overlap>0 and len(threads)==4
data=dict(workers=summary,overlapMs=overlap,launchedHost=sha(d/'next-forge.exe'),reader=sha(root/'dist/forge.exe'))
(root/'dist/证据样本/四线施工-0.8复核.json').write_text(json.dumps(data,indent=2,ensure_ascii=False),encoding='utf8')
print('PASS four simultaneous real workers, ms',overlap)

