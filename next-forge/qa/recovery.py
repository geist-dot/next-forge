"""Crash one private test engine after acceptance. Never address a process discovered by name."""
import os,subprocess,time,uuid,json,sys,shutil
from pathlib import Path
from forge_test import scratch
root=Path(__file__).resolve().parents[1]
test=scratch/uuid.uuid4().hex
from test_files import stage, launch
bin_dir=Path(sys.argv[1]).resolve() if len(sys.argv)>1 else root/'target'/'release'
stage(test,bin_dir,root/'dist/engine/bin/codex.exe')
home=test/'home'
os.environ['NEXT_FORGE_HOME']=str(home)
print(test,flush=True)
with launch(test, [test/'forge.exe'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding="utf8") as cli:
    def call(cmd,**args):
        cli.stdin.write(json.dumps(dict(cmd=cmd,**args))+'\n')
        cli.stdin.flush()
        r=json.loads(cli.stdout.readline())
        assert r['ok'],r
        return r['result']
    def wait_for(f):
        for _ in range(300):
            if f(): return
            time.sleep(.06)
        raise RuntimeError("timeout")
    def owned_engine():
        p=launch(test, [test/'next-forge.exe','--engine'],creationflags=subprocess.CREATE_NO_WINDOW)
        lock=home/'engine.lock'
        def held():
            if p.poll() is not None:raise RuntimeError("lost lease")
            try: lock.read_text()
            except PermissionError:return True
            except FileNotFoundError:pass
            return False
        wait_for(held)
        return p
    call("state")
    process=owned_engine()
    q=dict(op='stable-id',mode="lab",prompt="Crash during a local synthetic turn")
    a=call('new',**q)['id']
    wait_for(lambda:call('get',id=a)['status']=='running')
    turn=call('get',id=a)['turn']
    late='--after-patch' in sys.argv
    if late:
        path=Path(call('get',id=a)['path'])/'checkpoint-1.md'
        wait_for(path.exists)
    process.kill()
    process.wait(timeout=8)
    process=owned_engine()
    try:
        wait_for(lambda:call('get',id=a)['status']=='unknown')
        assert a==call('new',**q)['id']
        time.sleep(1)
        w=call('get',id=a)
        assert w['status']=='unknown' and w['turn']==turn
        assert sum(v['kind']=='turn.dispatch' for v in call('events',id=a)['events'])==1
        print("PASS crash after receipt, original turn preserved, no repeat dispatch")
        if late:
            data=call('calls',id=a)
            assert data['source']['state'] in ('partial','gap'),data['source']
            assert len(data['calls'])==2 and data['calls'][-1]['tool']=='apply_patch'
            measurement=call('evidence',id=a,seq=data['measurementEvent'])
            assert measurement['afterRecovery'] and measurement['changed']==1, measurement
            assert path.exists() and w['digest']==measurement['digest']
            assert call('reconcile',id=a,rev=1)==data['source']
            print('PASS file verified separately after host loss, source partial and terminal unknown')
    finally:
        process.terminate()
        process.wait(timeout=8)
        cli.stdin.close()

