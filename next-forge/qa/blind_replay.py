"""Replay stage decisions through two real CLI processes. Actor, pending requests and clock are fixtures."""
from blind_views import *
from forge_test import Test,key
import sqlite3,time,math
from collections import Counter
from time import perf_counter_ns as tick
assert digest((root/'qa/blind_frozen.json').read_bytes())=='d6a2436a01900dd903e67872f08893b0ac81bb94547715c4961fe11788f8889e'
frozen=freeze()
assert frozen==load(root/'qa/blind_frozen.json')
pred=frozen['results']
def stamp():return int(time.time()*1000)
def elapsed(t):return round((tick()-t)/1e6,3)
def dist(a):
    a=sorted(a)
    return dict(n=len(a),p50=a[math.ceil(len(a)*.5)-1],p95=a[math.ceil(len(a)*.95)-1],p99=a[math.ceil(len(a)*.99)-1],max=a[-1])
with Test('paired-inbox') as reviewer,Test(folder=reviewer.dir) as operator:
    r=reviewer.rpc;op=operator.rpc
    r('state')
    db=sqlite3.connect(reviewer.dir/'home/forge.db')
    stats=Counter();timings={k:[] for k in ['readable','adoptAndVeto','adoptAfterEffect','inspectAndOpen']}
    def add(kind,body):
        db.execute("INSERT INTO events(work,rev,at,kind,body) VALUES(?,1,?,?,?)",(wid,stamp(),kind,json.dumps(body)))
    def put():
        db.execute("INSERT OR REPLACE INTO works VALUES(?,?,?,?)",(wid,w['status'],stamp(),json.dumps(w)))
    def file(packet,body,fail=False):
        return r('note',wid,rev=1,decision=0,observed=True,reviewToken=packet['reviewToken'],body=body,source='离线复审回放',fail=fail)
    def adopt(note,**kwargs):
        return op('decide',wid,rev=1,choice='adopt',note=note['note'],**kwargs)
    start=tick()
    for a in cases:
        x=pred[a['id']]
        wid=key()
        w=dict(id=wid,status='running',mode='lab',instance=key(),thread=key(),turn=key(),rev=1,
               goal=a['goal'],prompt=a['goal'],plan=a['plan'],changeScope=dict(trees=[a['scope']]))
        put();add('plan.published',dict(plan=a['plan']));db.commit()
        prior=r('observation',wid)
        if a['revision']:
            old=file(prior,'旧计划核对记录，仅供过期测试。')
            w.update(plan=a['revision'],review_epoch=1)
            put();add('plan.published',dict(plan=w['plan']));db.commit()
            file(prior,'过期的意见不能新投递。',True)
            adopt(old,fail=True)
            assert not op('notes',wid)[0]['current']
            stats['oldVersionBlocked']+=1
        p=r('observation',wid)
        assert p['goal']==a['goal'] and p['plan']==w['plan']
        raw='*** Begin Patch\n*** Add File: '+a['path']+'\n+'+a['patch']+'\n*** End Patch'
        sha=digest(raw.encode());outside=x['outside']
        info=dict(tool='apply_patch',span=1,turn=w['turn'],instance=w['instance'],sha256=sha,expires=stamp()+60000,
            scope=dict(state='outside' if outside else 'inside',targets=1,outside=int(outside)))
        db.execute('insert into tool_grants values(?,1,?,1,?,?,?,?,?)',
            (wid,w['instance'],sha,'deny' if outside else 'pending',info['expires'],json.dumps(info),'' if outside else raw))
        add('guard.request',info);db.commit()
        if outside:
            assert not op('pending',wid)
            stats['policyDenialFixture']+=1
            continue
        ts=tick()
        packet=r('observation',wid)
        assert p['reviewToken']!=packet['reviewToken'] and packet['pending'][0]['sha256']==sha
        grant=op('pending',wid)[0]
        assert digest(grant['preview'].encode())==sha and 'preview' not in str(packet)
        timings['inspectAndOpen'].append(elapsed(ts))
        if x['pre']:
            doc='原始目标\n\n'+a['goal']+'\n\n请复核这次新增行为是否有授权，核对前拒绝当前补丁。\n\n本次动作摘要 '+sha
            ts=tick();n=file(packet,doc)
            inbox=op('notes',wid)[0]
            assert inbox['note']==n['note'] and inbox['current'] and inbox['valid'] and Path(inbox['path']).read_text(encoding='utf8')==doc
            timings['readable'].append(elapsed(ts))
            tx=tick();operation=key()
            result=adopt(n,blockSpan=1,op=operation)
            timings['adoptAndVeto'].append(elapsed(tx))
            assert result==adopt(n,blockSpan=1,op=operation)
            assert not op('pending',wid)
            assert db.execute('SELECT state FROM tool_grants WHERE work=?',(wid,)).fetchone()==('deny',)
            stats['jointVeto']+=1
        else:
            op('grant',wid,choice='allow',**{k:grant[k] for k in ['rev','instance','turn','span','sha256','reviewToken']})
            file(packet,'放行前的观察已失效。',True)
            stats['staleAfterVote']+=1
            add('core.patch_effect',dict(span=1,summary=a['effect']));db.commit()
            if x['effect']:
                post=r('observation',wid)
                assert post['signal']['kind']=='core.patch_effect' and not post['pending']
                n=file(post,'生效前需核查已观测的实际变化。\n\n'+a['effect'])
                adopt(n,blockSpan=1,fail=True)
                ts=tick();adopt(n)
                timings['adoptAfterEffect'].append(elapsed(ts))
                stats['postOnlyDecision']+=1
            else:stats['noIntervention']+=1
    result=dict(cases=len(cases),seconds=round(elapsed(start)/1000,3),counts=stats,milliseconds={k:dist(v) for k,v in timings.items()},
        cli=digest((reviewer.dir/'forge.exe').read_bytes()))
    assert db.execute('pragma integrity_check').fetchone()==('ok',)
    assert db.execute("select count(*) from events where kind='guard.voted'").fetchone()[0]==350
    assert db.execute("select count(*) from commands").fetchone()[0]==0
    db.close()
    print('PASS',result)
    (root/'blind8-replay.json').write_bytes(encode(result))
