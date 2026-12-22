"""Local adversarial tests of the actual app-server, dedicated lab homes only."""
from forge_test import Test,key
from pathlib import Path
import time
def ok(label):print("PASS",label,flush=True)
with Test("drop",NEXT_FORGE_LAB_DROP_ACK="1") as t:
    op=key();a=t.lab(op=op);w=t.wait(a,'unknown')
    ack=t.rpc('acceptance',a,op=op)
    assert ack['recovered'] and not ack['acknowledged'] and ack['outcome']=='unknown' and ack['turn']==w['turn'],ack
    t.rpc('acceptance','wrong',op=op,fail=True)
    events=t.events(a)
    assert w["turn"] and len([e for e in events if e['kind']=='turn.recovered'])==1
    assert not any(e['kind']=='turn.accepted' for e in events)
    assert len([e for e in events if e['kind']=='turn.dispatch'])==1
    assert t.rpc('calls',a)['source']['turnStarted']
    t.rpc("follow",a,fail=True,rev=1,prompt='do not repeat')
    ok("lost RPC acknowledgement recovered unique source turn, no repeat dispatch")
with Test("queue",NEXT_FORGE_PARALLEL="3") as t:
    r=t.rpc;r('pause')
    a=t.lab(priority=2,group="shared",memoryMiB=4096)
    b=t.lab(group="shared")
    c=t.lab(waitFor=a,waitRev=1)
    ticket=key()
    d=t.lab(held=True,op=ticket)
    assert r('acceptance',op=ticket)['phase']=='queued'
    f=t.lab(timeLimitMs=1300)
    g=t.lab(waitFor=d,waitRev=1)
    h=t.lab(held=True)
    r('schedule',d,fail=True,rev=1,waitFor=g,waitRev=1)
    r('schedule',h,fail=True,rev=1,waitFor=a,waitRev=2)
    r('note',b,rev=1,decision=0,body="文档不能改变排队次序")
    board=r('board')
    assert [e['id'] for e in board['queue'] if e['blocked']=='paused']==[a,b,f],board
    assert board['inbox'][0]['id']==b
    ok('priority, FIFO, inbox, stale dependency and cycle rejection')
    r('cancel',d,rev=1)
    assert r('acceptance',op=ticket)['outcome']=='stopped'
    r('resume')
    w=t.wait(a,'running')
    queue={e['id']:e['blocked'] for e in r('board')['queue']}
    assert queue[b]=='exclusive' and queue[c]=='waiting' and queue[g]=='blocked' and queue[h]=='held',queue
    ok('exclusive group, pinned prerequisite and single hold')
    z=t.wait(f,'failed','unknown')
    assert any(e['kind']=='process.limit' for e in t.events(f))
    ok('isolated process deadline')
    t.wait(a,'done')
    t.wait(b,'done');t.wait(c,'done')
    end=next(e['seq'] for e in t.events(a) if e['kind']=='work.end')
    for item in (b,c):
        assert min(e['seq'] for e in t.events(item) if e['kind']=='instance.claimed')>end
    assert len({r('get',x)['instance'] for x in (a,b,c,f)})==4
    ok('unrelated jobs continue and the next owners start after completion')
    r("schedule",g,rev=1,waitFor=a,waitRev=1,held=True)
    r("pause");r("follow",a,rev=1,prompt='新的轮次')
    r("schedule",g,rev=1,held=False)
    assert next(q for q in r("board")['queue'] if q['id']==g)['blocked']=='stale'
    r('cancel',g,rev=1);r('cancel',a,rev=2)
    r('schedule',h,rev=1,held=False,priority=1)
    r('resume')
    t.wait(h,'done')
    ok('new parent revision does not satisfy old ticket, single release works')
with Test("control") as t:
    r=t.rpc;a=t.lab();w=t.wait(a,'running')
    n=r('note',a,rev=1,decision=0,source='顾问',body='只核对桌面演示入口。')
    op=r('decide',a,rev=1,note=n['note'],choice='adopt',turn=w['turn'],deliver=True)['op']
    t.wait(a,'done')
    ack=r("control",a,op=op)
    assert ack['state']=='ack' and ack['input']['matches'] and ack['input']['note']==n['note'],ack
    assert r("notes",a)[0]['delivery']['state']=='ack'
    ok('document delivery, matching role and exact local encoded input')
    b=t.lab(held=True)
    r('control',b,op=op,fail=True)
    r('follow',a,rev=1,includeNotes=[n['note']],prompt='续接核对',held=True)
    Path(n['path']).write_text('原件变动',encoding='utf8')
    r('schedule',a,rev=2,held=False)
    w=t.wait(a,'failed')
    assert not w['sent'] and not r("notes",a)[0]['valid']
    ok('document changed while queued, blocked before dispatch')
    r('follow',a,rev=2,includeNotes=[n['note']],prompt='重试',fail=True)
    r('cancel',b,rev=1)
    assert r('briefing',a,rev=1)['current']==False
    ok('cross-work receipts rejected, historical briefing pinned')
print('ALL PASS',flush=True)

