"""Restart our isolated engine with four live local Codex processes held at patch review."""
from forge_test import Test,key,root
from pathlib import Path
import time,subprocess,json
N=4
with Test('multirecover',NEXT_FORGE_PARALLEL=str(N)) as t:
    r=t.rpc
    r('state')
    def wait(f):
        until=time.monotonic()+100
        while time.monotonic()<until:
            if f():return
            time.sleep(.025)
        raise TimeoutError('lab engine did not advance')
    def engine():
        p=subprocess.Popen([t.dir/'next-forge.exe','--engine'],env=t.env,cwd=t.dir,creationflags=subprocess.CREATE_NO_WINDOW)
        def owned():
            assert p.poll() is None
            try:(t.dir/'home/engine.lock').read_text()
            except PermissionError:return True
            except FileNotFoundError:return False
            return False
        wait(owned)
        return p
    p=engine()
    try:
        ops=[dict(op=key(),mode='lab',prompt='核对本地演练记录 '+key(),guard=dict(reviewTools=['apply_patch'])) for _ in range(N)]
        ids=[r('new',**q)['id'] for q in ops]
        wait(lambda:len(r('board')['pending'])==N)
        pinned=[r('get',i)['turn'] for i in ids]
        assert all(pinned) and len(set(pinned))==N
        print('READY',N,flush=True)
        p.kill()
        p.wait(timeout=10)
        start=time.monotonic_ns()
        p=engine()
        visible={}
        def restored():
            for x in r('state')['works']:
                if x['status']=='unknown' and x['id'] not in visible:
                    w=x['id']
                    v=r('calls',w,fresh=True)
                    assert v['source']['state']=='partial' and v['source']['confirmed']>0
                    assert not r('pending',w)
                    visible[w]=(time.monotonic_ns()-start)//1000000
            return len(visible)==N
        wait(restored)
        for w,op,turn in zip(ids,ops,pinned):
            assert r('new',**op)['id']==w
            job=r('get',w)
            assert job['turn']==turn and job['status']=='unknown'
            assert not (Path(job['path'])/'checkpoint-1.md').exists()
            assert sum(e['kind']=='turn.dispatch' for e in t.events(w))==1
        report=dict(workers=N,visibleMs=sorted(visible.values()),pending=len(r('board')['pending']),redeliveries=0,patches=0)
        assert report['pending']==0
        (root/'restart8.json').write_text(json.dumps(report,indent=2))
        print('PASS',report,flush=True)
    finally:
        if p.poll() is None:p.kill()
        p.wait(timeout=10)

