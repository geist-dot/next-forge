"""Two real private Codex processes + a disposable merge/deploy fixture. No paid model."""
from forge_test import Test,key,root
from pathlib import Path
import time,sqlite3,json,subprocess,shutil
scope=dict(files=['checkpoint-1.md'])
rules=dict(reviewTools=['apply_patch'])
def pending(w):
    for _ in range(1000):
        p=r('pending',w)
        if p:return p[0]
        q=r('get',w)
        assert q['status'] in ('queued','starting','running'),(q['status'],q['error'][:140])
        time.sleep(.06)
    raise TimeoutError('pending')
def grant(x,token=True):
    p={k:x[k] for k in ['rev','instance','turn','span','sha256']}
    if token:p.update(reviewToken=x['reviewToken'])
    return dict(choice='allow',**p)
def outcome(w,allow,rev=1):
    q=t.wait(w,'done')
    c=r('calls',w,rev=rev)
    assert c['source']['state']=='continuous'
    a=next(x for x in c['calls'] if x['tool']=='apply_patch')
    assert a['gate']['allowed']==allow and bool(a['patch'])==allow
    assert allow or not any(e.get('phase')=='handler_entered' for e in a['stages'])
    assert (Path(q['path'])/f'checkpoint-{rev}.md').is_file()==allow
    return q
def review(w):
    with subprocess.Popen([t.dir/'forge.exe','mcp',w],env=t.env,cwd=t.dir,stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8') as m:
        def call(method,**kw):
            m.stdin.write(json.dumps(dict(jsonrpc='2.0',id=1,method=method,params=kw))+'\n');m.stdin.flush()
            return json.loads(m.stdout.readline())['result']
        call('initialize',protocolVersion='2025-06-18')
        status=json.loads(call('tools/call',name='forge_status',arguments={})['content'][0]['text'])
        assert 'preview' not in str(status) and 'checkpoint-1.md' not in str(status)
        assert status['scopeBound'] and status['pending'][0]['scope']['state']=='inside'
        payload=dict(operation=key(),rev=1,decision=0,body='核查演示是否需要此修改。',reviewToken=status['reviewToken'])
        out=call('tools/call',name='forge_review',arguments=payload)
        m.stdin.close()
        note=r('notes',w)[0]
        assert out['content'][0]['text']==note['path'] and note['current']
        assert note['observation']['pending']==status['pending']
        return note['note']
with Test('scope') as t:
    r=t.rpc
    for obj in [{},dict(files=['../x']),dict(trees=['src','Src']),dict(files=['a:b']),dict(files=['a'],typo=True)]:
        r('new',mode='lab',prompt='拒绝非法范围',changeScope=obj,fail=True)
    a,b=[t.lab(changeScope=scope,guard=rules) for _ in range(2)]
    x,y=pending(a),pending(b)
    r('grant',b,fail=True,**grant(y,False))
    n=review(a);m=review(b)
    decision=dict(rev=1,choice='adopt',deliver=True,note=n,turn=x['turn'],blockSpan=x['span'],op=key())
    for changes in [dict(blockSpan=x['span']+100),dict(choice='dismiss'),dict(turn='stale')]:
        r('decide',a,fail=True,**{**decision,**changes})
        assert pending(a)['sha256']==x['sha256'] and r('notes',a)[0]['current']
    r('grant',b,**grant(y))
    r('decide',b,rev=1,note=m,choice='adopt',blockSpan=y['span'],fail=True)
    assert not r('notes',b)[0]['current']
    assert r('decide',a,**decision)==r('decide',a,**decision)
    outcome(a,False);outcome(b,True)
    receipt=r('control',a,op=decision['op'],stateOnly=True)['state']
    assert len([e for e in t.events(a) if e['kind']=='guard.voted'])==1
    print('PASS concurrent denial, adoption transaction rollback, stale grant and separate approval, steer',receipt,flush=True)
    c=t.lab(changeScope=dict(trees=['desktop']))
    outcome(c,False)
    r('follow',c,rev=1,changeScope=scope,prompt='扩大范围',fail=True)
    r('follow',c,rev=1,guard={},prompt='继续核对')
    outcome(c,False,2)
    assert [e['rev'] for e in t.events(c) if e['kind']=='guard.request' and e['data']['reason']=='outside_scope']==[1,2]
    print('PASS out-of-scope rejected before handler in both turns',flush=True)
    w=t.lab(guard=rules,changeScope=scope)
    p=pending(w)
    work=Path(r('get',w)['path'])
    orig=t.dir/'disposable-original';orig.mkdir()
    shutil.copyfile(work/'BRIEF.md',orig/'BRIEF.md')
    (orig/'BRIEF.md').write_text('用户保留的改动',encoding='utf8')
    (orig/'user.md').write_text('用户新增',encoding='utf8')
    baseline={f.name:f.read_bytes() for f in orig.iterdir()}
    # Simulate writes from a different tool that bypassed the patch parser.
    (work/'BRIEF.md').unlink()
    (work/'rogue.md').write_text('副本外溢文件',encoding='utf8')
    r('grant',w,**grant(p))
    q=outcome(w,True)
    assert {v['path']:v['inScope'] for v in r('changes',w)}=={'BRIEF.md':False,'rogue.md':False,'checkpoint-1.md':True}
    db=sqlite3.connect(t.dir/'home/forge.db')
    def setwork(q):
        db.execute("update works set body=? where id=?",(json.dumps(q),w));db.commit()
    q.update(mode='copy',project=str(orig));setwork(q)
    args=dict(rev=1,digest=q['digest'])
    r('accept',w,**args)
    bad=t.wait(w,'done')
    assert not bad['published'] and bad['error']
    base=work.parent/'base.json';before=base.read_bytes()
    base.write_text('{}')
    r('compare',w,rev=1,fail=True)
    base.write_bytes(before)
    plan=r('compare',w,rev=1)
    assert plan['excludedChanges']==2 and not plan['conflicts']
    assert {v['path'] for v in plan['changes'] if v.get('excluded') and v['side']=='original'}=={'BRIEF.md','rogue.md'}
    r('combine',w,token=plan['token'],**args)
    released=t.wait(w,'released')
    seq=r('briefing',w)['deliveries'][0]['seq']
    apply=dict(mode='apply',rev=1,seq=seq)
    pre=r('deploy_preview',w,**apply)
    setwork(dict(released,changeScope=None))
    r('deploy_preview',w,fail=True,**apply)
    setwork(released)
    base.write_text('{}')
    r('deploy',w,confirm=True,op=key(),token=pre['token'],fail=True,**apply)
    base.write_bytes(before)
    def current():return {f.name:f.read_bytes() for f in orig.iterdir()}
    assert current()==baseline
    result=r('deploy',w,confirm=True,op=key(),token=pre['token'],**apply)
    assert result['state']=='applied' and current()=={**baseline,'checkpoint-1.md':(work/'checkpoint-1.md').read_bytes()}
    undo=dict(mode='rollback',deployment=result['deployment'],rev=1)
    back=r('deploy_preview',w,**undo)
    assert r('deploy',w,op=key(),confirm=True,token=back['token'],**undo)['state']=='restored'
    assert current()==baseline
    assert db.execute('pragma integrity_check').fetchone()==('ok',)
    db.close()
    print('PASS excluded add/delete, preserved user edit/add, scoped write and rollback, refused policy and base changes',flush=True)
    (root/'scope9.json').write_text(json.dumps(dict(scopedTurns=5,invalidScopes=5,deniedBeforeHandler=3,adoptSteer=receipt,rolledBackVotes=3,excluded=2,applied=1,restored=True),indent=2))
