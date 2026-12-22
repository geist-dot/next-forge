"""End-to-end checks. Uses a real Codex CLI with the local synthetic SSE service only."""
import sys, json, time, os, uuid, subprocess, shutil
from pathlib import Path
from forge_test import scratch

ROOT = Path(__file__).resolve().parents[1]
DATA = scratch / uuid.uuid4().hex
from test_files import stage, launch
bin_dir = Path(sys.argv[1]).resolve() if len(sys.argv)>1 else ROOT/"target"/"release"
stage(DATA,bin_dir,ROOT/'dist/engine/bin/codex.exe')
os.environ["NEXT_FORGE_HOME"] = str(DATA/"home")
p = launch(DATA, [str(DATA/"forge.exe")],stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8')
report=[]
def rpc(cmd, fail=False, **kw):
    if cmd in ['new','follow','cancel','steer','note','decide','pause','resume','resolve','accept']:
        kw.setdefault("op",uuid.uuid4().hex)
    p.stdin.write(json.dumps(dict(cmd=cmd,**kw))+'\n')
    p.stdin.flush()
    result=json.loads(p.stdout.readline())
    assert result['ok']!=fail, (cmd,result)
    return result.get('result',result)
def check(name,value):
    assert value,name
    print('PASS', name,flush=True)
    report.append(name)
def until(id,*statuses):
    end=time.monotonic()+80
    while time.monotonic()<end:
        w=rpc('get',id=id)
        if w["status"] in statuses:
            return w
        assert w["status"] not in ('unknown','failed','stopped'),w
        time.sleep(.15)
    raise RuntimeError("timeout "+str(w))
def events(i,limit=4):
    pos=0;ev=[]
    while True:
        r=rpc('events',id=i,after=pos,limit=limit)
        if not r['events']:return ev
        assert pos<r['cursor']
        ev.extend(r['events']);pos=r['cursor']
try:
    print(DATA,flush=True)
    rpc("pause")
    q=dict(op='click',mode="lab",prompt="桌面演示目标 A",profile="检查并且公开计划。")
    a=rpc('new',**q)['id']
    check('idempotent click', rpc('new',**q)['id']==a)
    rpc('new',fail=True,**(q|dict(prompt="changed")))
    rpc('new',fail=True,mode="copy",prompt="no permission")
    b=rpc('new',mode="lab",prompt="独立对照 B")['id']
    time.sleep(.6)
    check('queue paused',rpc('get',id=a)['status']==rpc('get',id=b)['status']=='queued')
    rpc("resume")
    w=until(a,'running');v=until(b,'running')
    check('independent instances',w['thread']!=v['thread'] and w['instance']!=v['instance'])
    rpc('steer',fail=True,id=a,rev=1,turn=v['turn'],prompt='stale')
    rpc('steer',id=a,rev=1,turn=w['turn'],prompt='请检查是否需要联机挂起')
    rpc('cancel',id=b,rev=1)
    check('targeted interrupt',until(b,'stopped')['status']=='stopped')
    w=until(a,'done')
    e=events(a)
    check('cursor replay',e==events(a,300))
    check('definitive steer response',any(x['kind']=='control.receipt' and x['data']['state']=='ack' for x in e))
    check('model-boundary observation',any(x['kind']=='request.observed' and x['data']['developerPresent'] and x['data']['goalPresent'] for x in e))
    check('two-way plan tool', any(x['kind']=='plan.published' for x in e) and any(x['kind']=='request.observed' and x['data']['planAccepted'] for x in e))
    check('evidence identity', all(call['data']==rpc('evidence',id=a,seq=call['seq']) for call in e))
    check('real patch measured',Path(w['path'],'checkpoint-1.md').is_file() and len(rpc('changes',id=a))==1)
    with launch(DATA, [str(DATA/'forge.exe'),'mcp',a],stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8') as m:
        def mcp(method,**args):
            m.stdin.write(json.dumps(dict(jsonrpc="2.0",id=1,method=method,params=args))+'\n')
            m.stdin.flush()
            return json.loads(m.stdout.readline())['result']
        mcp('initialize',protocolVersion="2025-06-18")
        check('MCP work boundary',len(mcp('tools/list')['tools'])==5 and mcp('tools/call',name='forge_status',arguments=dict(work=b))['isError'])
        brief=json.loads(mcp('tools/call',name='forge_briefing',arguments={})['content'][0]['text'])
        check('MCP summary scoped',brief['rev']==1 and 'path' not in str(brief) and 'goal' not in brief and mcp('tools/call',name='forge_briefing',arguments=dict(work=b))['isError'])
        s=mcp('tools/call',name='forge_status',arguments={})
        check('MCP progress',json.loads(s['content'][0]['text'])['plan']==w['plan'])
        acts=json.loads(mcp('tools/call',name='forge_calls',arguments={})['content'][0]['text'])
        check('MCP scoped tool evidence',acts['rev']==1 and all('call' not in c and 'arguments' not in c for c in acts['calls']))
        token=json.loads(s['content'][0]['text'])['reviewToken']
        payload=dict(operation="review",rev=1,decision=0,body="核对实际交付条件。")
        check("MCP rejects unpinned review",mcp('tools/call',name='forge_review',arguments=payload)['isError'])
        check("MCP rejects stale review",mcp('tools/call',name='forge_review',arguments=dict(payload,reviewToken='0'*64))['isError'])
        ret=mcp('tools/call',name='forge_review',arguments=dict(payload,reviewToken=token))
        m.stdin.close()
    n=rpc('notes',id=a)[0]
    check('path only delivery',ret['content'][0]['text']==n['path'] and n['current'])
    n2=rpc('note',id=a,rev=1,decision=0,body='另一份意见。',source="QA")
    rpc('decide',id=a,rev=1,note=n['note'],choice="adopt")
    rpc('decide',fail=True,id=a,rev=1,note=n2['note'],choice="adopt")
    check('versioned document',Path(n['path']).is_file())
    rpc('accept',fail=True,id=a,rev=1,digest="stale")
    rpc('accept',id=a,rev=1,digest=w["digest"])
    d=until(a,'released')
    check('verified delivery',Path(d['published'],'project','checkpoint-1.md').is_file())
    rpc('follow',id=a,rev=1,prompt='续接后再次核验')
    rpc('follow',fail=True,id=a,rev=1,prompt='不能误投')
    z=until(a,'done')
    check('same thread, new turn',z['thread']==w['thread'] and z['turn']!=w['turn'] and z['rev']==2)
    check('old delivery unchanged',Path(z['path'],'checkpoint-2.md').exists() and not Path(d['published'],'project','checkpoint-2.md').exists())
    Path(z['path'],'checkpoint-2.md').write_text("changed before approval")
    rpc('accept',id=a,rev=2,digest=z['digest'])
    check('reject changed bytes',bool(until(a,'done')['error']))
    print('ALL PASS',len(report),flush=True)
finally:
    (DATA/'report.json').write_text(json.dumps(report,ensure_ascii=False),encoding='utf8')
    p.stdin.close()
    p.wait(timeout=5)

