"""Submit as soon as turn/start is acknowledged, even when turn/started is still in flight."""
import sys,json,uuid,time,os,subprocess,shutil
from pathlib import Path
from forge_test import scratch
base=Path(__file__).resolve().parents[1]
folder=scratch/uuid.uuid4().hex
from test_files import stage, launch
os.environ['NEXT_FORGE_HOME']=str(folder/'home')
bin_dir=Path(sys.argv[1]).resolve() if len(sys.argv)>1 else base/'target'/'release'
stage(folder,bin_dir,base/'dist/engine/bin/codex.exe')
print(folder,flush=True)
with launch(folder, [folder/'forge.exe'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding="utf8") as p:
    def rpc(cmd,**kw):
        p.stdin.write(json.dumps(dict(cmd=cmd,op=uuid.uuid4().hex,**kw))+'\n')
        p.stdin.flush()
        r=json.loads(p.stdout.readline())
        assert r['ok'],r
        return r['result']
    ids=[rpc('new',mode="lab",prompt="检查提前取消 "+str(i))['id'] for i in range(8)]
    sent=set();done=set();early=0
    end=time.monotonic()+60
    while len(done)<len(ids) and time.monotonic()<end:
        for id in ids:
            if id in done:continue
            w=rpc('get',id=id)
            assert w['status'] not in ['failed','unknown','done'],w
            if w['turn'] and id not in sent:
                rpc('cancel',id=id,rev=1)
                sent.add(id)
            if w['status']=='stopped':
                events=rpc('events',id=id)['events']
                kinds=[x['kind'] for x in events]
                early+=int(kinds.index('control.queued')<kinds.index('turn/started'))
                assert not any(x['kind']=='control.receipt' and x['data']['state']=='rejected' for x in events)
                assert not Path(w['path'],'checkpoint-1.md').exists()
                done.add(id)
        time.sleep(.005)
    p.stdin.close()
    assert len(done)==8
    print(f"PASS {len(done)} targeted interrupts, {early} queued before turn/started, no patch")

