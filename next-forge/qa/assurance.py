"""Live private command run, then offline copy-mode fixture with a disposable project."""
import json, sqlite3, shutil
from pathlib import Path
from forge_test import Test,root,key
with Test('assurance',NEXT_FORGE_LAB_STREAM='burst') as t:
    r=t.rpc
    w=t.lab(archiveMiB=8,retainRaw=True)
    state=t.wait(w,'done',timeout=120)
    def check(**kw):return r('release_check',w,rev=1,**kw)
    proof=check()
    assert proof['requestCount']>=2 and proof['inputCount']==2 and proof['sourceBytes']==4195366
    assert proof==check()
    r('release_check',w,rev=2,fail=True)
    print('PASS strict check for complete input, response, source and full command',flush=True)
    home=t.dir/'home'
    work=home/'work'/w
    archive,=work.glob('*.farc')
    payload=archive.read_bytes()
    journal=work/(state['instance']+'.ndjson')
    source=journal.read_bytes()
    journal.write_bytes(source[:-1])
    check(fail=True)
    journal.write_bytes(source)
    db=sqlite3.connect(home/'forge.db')
    for kind,field in [('core.request_encoded','sha256'),('core.context_index','request'),('context.prepared','inputSha256')]:
        seq,old=db.execute("select seq,body from events where kind=? limit 1",(kind,)).fetchone()
        db.execute("update events set body=json_set(body,?,?) where seq=?",('$.'+field,'0'*64,seq));db.commit()
        check(fail=True)
        db.execute("update events set body=? where seq=?",(old,seq));db.commit()
    assert check()==proof
    print('PASS truncated journal and changed request, context index and prepared task rejected',flush=True)
    original=t.dir/'isolated-original';original.mkdir()
    shutil.copyfile(Path(state['path'])/'BRIEF.md',original/'BRIEF.md')
    base=(original/'BRIEF.md').read_bytes()
    state.update(mode='copy',project=str(original))
    db.execute('update works set body=? where id=?',(json.dumps(state),w));db.commit();db.close()
    assert Path(r('get',w)['project']).resolve()==original.resolve() and original.is_relative_to(t.dir)
    proof=check()
    plan=r('compare',w,rev=1)
    def combine(token,fail=False):
        return r('combine',w,rev=1,digest=state['digest'],token=plan['token'],evidenceToken=token,fail=fail)
    combine('',True)
    combine('0'*64)
    bad=t.wait(w,'done')
    assert bad['error'] and not bad['published']
    archive.write_bytes(payload[:-1]);check(fail=True)
    combine(proof['token'])
    bad=t.wait(w,'done')
    assert bad['error'] and not bad['published']
    archive.write_bytes(payload);assert check()==proof
    combine(proof['token'])
    final=t.wait(w,'released')
    assert final['evidence_token']==proof['token']
    delivery=r('briefing',w)['deliveries'][0]['seq']
    assert r('verify',w,seq=delivery)['valid']
    print('PASS publishing rejected stale proof and missing archive tail, successful rerun after restoration',flush=True)
    args=dict(mode='apply',seq=delivery,rev=1)
    pre=r('deploy_preview',w,**args)
    archive.write_bytes(b'bad')
    r('deploy_preview',w,fail=True,**args)
    op=key()
    err=r('deploy',w,op=op,token=pre['token'],confirm=True,fail=True,**args)
    assert 'archive' in err or '归档' in err,err
    assert list(original.iterdir())==[original/'BRIEF.md']
    archive.write_bytes(payload)
    live=r('deploy',w,op=op,token=pre['token'],confirm=True,**args)
    assert live['state']=='applied' and (original/'checkpoint-1.md').is_file()
    archive.write_bytes(b'bad')
    undo=dict(mode='rollback',deployment=live['deployment'],rev=1)
    plan=r('deploy_preview',w,**undo)
    assert r('deploy',w,op=key(),token=plan['token'],confirm=True,**undo)['state']=='restored'
    assert list(original.iterdir())==[original/'BRIEF.md'] and (original/'BRIEF.md').read_bytes()==base
    archive.write_bytes(payload);assert check()==proof
    print('PASS pre-apply corruption rejected, restored archive allowed guarded application, rollback independent',flush=True)
    (root/'assurance9.json').write_text(json.dumps({k:proof[k] for k in ('version','requestCount','sourceRecords','inputCount','streams','sourceBytes','reviewCalls')},indent=2))

