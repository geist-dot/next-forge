"""Use only private lab sessions and the bundled app-server. No external model."""
from forge_test import Test,key
import time,os
from pathlib import Path

def wait_permit(t,a):
    for _ in range(500):
        p=t.rpc('pending',a)
        if p:return p[0]
        row=t.rpc('get',a)
        assert row['status'] in ('queued','starting','running'),(row['status'],row['error'][:200])
        time.sleep(.08)
    raise TimeoutError('gate')
def grant(p,choice):
    return dict(choice=choice,**{k:p[k] for k in ['rev','instance','turn','span','sha256']})
def outcome(t,w,expected):
    result=t.wait(w,'done')
    assert (Path(result['path'])/'checkpoint-1.md').is_file()==expected
    v=t.rpc('calls',w)
    assert v['source']['state']=='continuous'
    c=next(x for x in v['calls'] if x['tool']=='apply_patch')
    assert c['gate']['allowed']==expected,c['gate']
    assert bool(c['patch'])==expected
    assert not any(e.get('phase')=='handler_entered' for e in c['stages']) if not expected else True
    return c
with Test('guard') as t:
    r=t.rpc
    policy=dict(reviewTools=['apply_patch'],generationLimit=5)
    a=t.lab(guard=policy)
    b=t.lab(guard=policy)
    x=wait_permit(t,a);y=wait_permit(t,b)
    assert all('checkpoint-1.md' in v['preview'] for v in (x,y))
    assert len(r('board')['pending'])==2
    assert not (Path(r('get',a)['path'])/'checkpoint-1.md').exists()
    print('PASS paused before patch, two isolated requests',flush=True)
    r('grant',b,fail=True,**grant(x,'allow'))
    r('grant',a,fail=True,**{**grant(x,'allow'),'sha256':'0'*64})
    op=key()
    assert r('grant',a,op=op,**grant(x,'allow'))==r('grant',a,op=op,**grant(x,'allow'))
    r('grant',a,fail=True,**grant(x,'allow'))
    r('grant',b,**grant(y,'deny'))
    outcome(t,a,True);outcome(t,b,False)
    print('PASS no cross-grant or replay, one authorized patch, one denial with no handler',flush=True)
    c=t.lab(guard={'denyTools':['apply_patch']})
    d=t.lab(guard={'maxTools':1})
    f=t.lab(guard={'generationLimit':1})
    outcome(t,c,False);outcome(t,d,False)
    print('PASS deny list and invocation budget',flush=True)
    w=t.wait(f,'failed','unknown','done')
    events=t.events(f)
    print('LIMIT',w['status'],[(e['data']['number'],e['data']['allowed']) for e in events if e['kind']=='core.generation_slot'],flush=True)
    assert len([e for e in events if e['kind']=='request.observed'])==1
    assert any(e['kind']=='core.generation_slot' and e['data']['allowed']==False for e in events)
    assert not (Path(w['path'])/'checkpoint-1.md').exists()
    print('PASS model ceiling, receiver saw exactly one request',flush=True)
    h=t.lab(guard={'reviewAll':True})
    q=wait_permit(t,h)
    r('cancel',h,rev=1)
    t.wait(h,'stopped','unknown')
    r('grant',h,fail=True,**grant(q,'allow'))
    assert not r('pending',h)
    print('PASS cancelled approval expires',flush=True)
original=Test('original')
original.env['NEXT_FORGE_CODEX']=str(Path(os.environ['APPDATA'])/'npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe')
with original as t:
    assert Path(t.env['NEXT_FORGE_CODEX']).is_file()
    a=t.lab(guard={'reviewAll':True})
    row=t.wait(a,'failed')
    assert not row['sent'] and not any(e['kind']=='turn.dispatch' for e in t.events(a))
    assert '控制' in row['error']
    print('PASS unsupported original CLI rejected before dispatch',flush=True)
    b=t.lab(archiveMiB=8,retainRaw=True)
    row=t.wait(b,'failed')
    assert not row['sent'] and not any(e['kind']=='turn.dispatch' for e in t.events(b))
    assert '归档' in row['error'] or '原始输出' in row['error'],row['error']
    print('PASS unsupported archive rejected before dispatch',flush=True)
print("GUARD PASS",flush=True)

