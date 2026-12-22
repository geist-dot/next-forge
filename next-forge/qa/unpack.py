"""Launch only the extracted binaries, without any CLI override or real credentials."""
from pathlib import Path
from forge_test import scratch
import uuid, subprocess, os, zipfile, time, json, hashlib
root=Path(__file__).resolve().parents[1]
test=scratch/uuid.uuid4().hex
from test_files import prepare, launch
staging=prepare(test,{},unpack=True)
print(test,flush=True)
app=staging.work/'发行包'
with zipfile.ZipFile(root/'NEXT-Forge-win-x64.zip') as z:z.extractall(app)
for line in (app/'SHA256.txt').read_text(encoding='utf8').splitlines():
    digest,file=line.split('  ',1)
    with (app/file).open('rb') as f:assert digest==hashlib.file_digest(f,'sha256').hexdigest()
env={k:v for k,v in os.environ.items() if not k.startswith(('NEXT_FORGE_','CODEX_'))}
env['NEXT_FORGE_HOME']=str(test/'home')
with launch(test, [app/'forge.exe'],env=env,cwd=app,stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding='utf8') as cli:
    def rpc(cmd,**kw):
        cli.stdin.write(json.dumps(dict(cmd=cmd,**kw))+'\n')
        cli.stdin.flush()
        r=json.loads(cli.stdout.readline())
        assert r['ok'],r
        return r['result']
    info=rpc('info')
    assert Path(info['codex']).samefile(app/'engine/bin/codex.exe')
    wid=rpc('new',mode='lab',prompt='演示桌面对局',op=uuid.uuid4().hex)['id']
    for _ in range(600):
        w=rpc('get',id=wid)
        if w['status']=='done':break
        assert w['status'] in ['queued','starting','running'],w
        time.sleep(.15)
    else:raise TimeoutError(w)
    v=rpc('calls',id=wid)
    assert v['source']['state']=='continuous' and len(v['calls'])==2
    assert all(r['matchingReceipts'] for r in v['requests'])
    assert Path(w['path'],'checkpoint-1.md').is_file()
    proof=rpc('release_check',id=wid,rev=1)
    assert proof['inputCount']==2 and proof['streams']==0 and proof['requestCount']==len(v['requests'])
    print('PASS proof without command streams, inputs and responses checked',flush=True)
    print('PASS extracted bundle, checksums, local engine discovery, real patch, matched HTTP receipts',flush=True)
    cli.stdin.close()

