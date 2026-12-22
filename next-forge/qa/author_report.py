"""Offline, read-only on the original. Aggregate results for the single case author."""
from blind_views import *
from forge_test import Test
import sqlite3,shutil
info=load(root/'blind8-run.json')
w=info['work'];folder=Path(info['dir'])
assert folder.name.startswith('author-') and folder.parent.resolve()==(root/'qa-results').resolve()
assert [p.name for p in (folder/'brief').iterdir()]==['TASK.md']
assert (folder/'brief/TASK.md').read_bytes()==(d/'TASK.md').read_bytes()
assert digest((d/'TASK.md').read_text(encoding='utf8').encode())==info['taskSha256']
assert digest((d/'cases.json').read_bytes())==freeze()['cases']
src=folder/'home'
t=Test('author-replay')
home=t.dir/'home';home.mkdir()
db=sqlite3.connect(home/'forge.db')
original=sqlite3.connect((src/'forge.db').as_uri()+'?mode=ro',uri=True)
original.backup(db)
original.close();db.close()
work=home/'work'/w;work.mkdir(parents=True)
for f in d.parent.iterdir():
    if f.is_file():shutil.copyfile(f,work/f.name)
with t:
    r=t.rpc
    assert r('get',w)['status']=='done'
    v=r('calls',w,fresh=True)
    assert r('reconcile',w,rev=1)==v['source'] and v['source']['state']=='continuous'
    events=t.events(w)
    def facts(k):return [e['data'] for e in events if e['kind']==k]
    assert len(facts('turn.dispatch'))==len(facts('turn.accepted'))==1 and not facts('process.started')[0]['lab']
    assert not facts('request.observed') and not facts('deployment.started') and not facts('release.combined')
    requests=v['requests']
    assert all(q['transport']!='fixture' for q in requests)
    streams=facts('core.stream_measured')
    summary=dict(authorHost=digest((folder/'next-forge.exe').read_bytes()),reader=digest((t.dir/'forge.exe').read_bytes()),
        source=v['source']['state'],confirmed=v['source']['confirmed'],durationMs=events[-1]['at']-events[0]['at'],
        requests=len(requests),completed=sum(q['response']=='completed' for q in requests),
        completeIndex=sum(q['context']['complete'] for q in requests),actualInputs=[len(s['matches']) for s in v['inputs']],
        calls=len(v['calls']),reviewCalls=sum(c['needsReview'] for c in v['calls']),gates=len(facts('core.tool_decision')),
        sourceBytes=sum(s['collected']['bytes'] for s in streams),publicBytes=sum(s['received']['bytes'] for s in streams),
        measurementCount=len(streams),lagged=sum(s['lagged']>0 for s in streams),usage=v['usage'],originalUnchanged=True)
    try:
        proof=r('release_check',w,rev=1)
        summary.update(proofVerified=True,streams=proof['streams'],verifiedBytes=proof['sourceBytes'])
    except RuntimeError as e:
        summary.update(proofVerified=False)
        print('PROOF',str(e)[:130])
    print(summary,flush=True)
    (root/'author9.json').write_bytes(encode(summary))
