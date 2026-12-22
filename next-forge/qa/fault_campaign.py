"""Run crash tests against a dedicated Rust lib-test build. Never launch a model."""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
import subprocess,json,os,uuid,sys,hashlib,shutil
from collections import Counter
root=Path(__file__).resolve().parents[1]
count=int(sys.argv[1]);jobs=int(sys.argv[2])
assert count>=jobs>=1 and jobs<=8 and count%jobs==0
data=[json.loads(line) for line in (root/'test-exe9.txt').read_text(encoding='utf-8-sig').splitlines()]
binaries=[Path(x['executable']) for x in data if x.get('executable') and x['target']['name']=='next_forge' and x['profile']['test']]
assert len(binaries)==1
exe=binaries[0]
path=root/'qa-results'/('abrupt-'+uuid.uuid4().hex)
from test_files import prepare, launch
prepare(path,{"worker.exe":exe})
print('TEST',path,flush=True)
binary=path/'worker.exe'
def run(i):
    home=path/str(i)/'home'
    home.mkdir(parents=True)
    (home/'crash.test').touch()
    env={k:v for k,v in os.environ.items() if not k.startswith(('NEXT_FORGE_','CODEX_'))}
    env.update(NEXT_FORGE_HOME=str(home),NEXT_FORGE_TEST_CAMPAIGN=json.dumps(dict(count=count//jobs,seed=20261215+i*123791)))
    output=path/f'worker-{i}.txt'
    with output.open('w',encoding='utf8') as f:
        with launch(path, [binary,'--exact','faults::campaign','--test-threads=1','--nocapture'],env=env,cwd=path,stdout=f,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW) as worker:
            status=worker.wait()
    if status:
        print(output.read_text(encoding='utf8')[-1400:],flush=True)
        raise subprocess.CalledProcessError(status,worker.args)
    return json.loads((home/'result.json').read_text(encoding='utf8'))
with ThreadPoolExecutor(jobs) as pool:
    checks=list(pool.map(run,range(jobs)))
sites=Counter()
for v in checks: sites.update(v['sites'])
assert sum(sites.values())==count and all(x['integrity']=='ok' for x in checks)
if count>=1000:assert len(sites)==34,sites
report=dict(workers=jobs,processExits=count,sites=dict(sorted(sites.items())),checks=checks,sha256=hashlib.sha256(binary.read_bytes()).hexdigest())
(root/f'crash-080-{count}.json').write_text(json.dumps(report,indent=2),encoding='utf8')
print('PASS',count,'abrupt child exits',len(sites),'sites',jobs,'databases',max(x['elapsedMs'] for x in checks),'ms',flush=True)

