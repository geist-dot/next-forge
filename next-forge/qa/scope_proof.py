"""End-to-end immutable scope, full proof and subsequent turn. No account."""
from forge_test import Test,root
import json,hashlib,sqlite3
from pathlib import Path
with Test('scope-proof') as t:
    r=t.rpc
    scope=dict(files=['checkpoint-1.md','checkpoint-2.md'],trees=['src/课程'])
    w=t.lab(changeScope=scope,archiveMiB=4,retainRaw=True)
    db=sqlite3.connect(t.dir/'home/forge.db')
    proofs=[]
    for rev in [1,2]:
        if rev==2:r('follow',w,rev=1,prompt='继续演练，保持限定范围。',archiveMiB=4,retainRaw=True)
        q=t.wait(w,'done')
        assert q['changeScope']==scope and q['rev']==rev
        events=[e for e in t.events(w) if e['rev']==rev]
        assert any(e['kind']=='request.observed' and e['data']['developerPresent'] for e in events)
        gate=next(e['data'] for e in events if e['kind']=='guard.request' and e['data']['tool']=='apply_patch')
        proof=r('release_check',w,rev=rev)
        assert proof['scopeSha256']==gate['scope']['policy'] and gate['scope']['state']=='inside'
        assert all(row['inScope'] for row in r('changes',w))
        assert (Path(q['path'])/f'checkpoint-{rev}.md').is_file()
        for s in [None,dict(files=['checkpoint-1.md','rogue.md'])]:
            db.execute("update works set body=? where id=?",(json.dumps(dict(q,changeScope=s)),w));db.commit()
            r('release_check',w,rev=rev,fail=True)
        db.execute("update works set body=? where id=?",(json.dumps(q),w));db.commit()
        assert proof==r('release_check',w,rev=rev)
        proofs.append({k:proof[k] for k in ['scopeSha256','requestCount','sourceRecords','inputCount']})
        r('accept',w,rev=rev,digest=q['digest'],evidenceToken=proof['token'])
        released=t.wait(w,'released')
        assert json.loads((Path(released['published'])/'MANIFEST.json').read_bytes())['changeScope']==scope
        print('PASS immutable scope and input proof',rev,flush=True)
    assert proofs[0]['scopeSha256']==proofs[1]['scopeSha256']
    db.close()
    (root/'scoped-proof8.json').write_text(json.dumps(proofs,indent=2))
