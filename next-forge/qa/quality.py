"""Assemble only aggregate verification evidence. No command text or local paths."""
from pathlib import Path
import json,hashlib,re
root=Path(__file__).resolve().parents[1]
def report(name):
    return json.loads((root/name).read_text(encoding='utf8'))
def sha(name):
    with (root/name).open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def passed(name):
    log=(root/name).read_text(encoding='utf-8-sig')
    assert 'PASS' in log and 'Traceback' not in log,name
for file in ['stream-burst.txt','stream-quota.txt','concurrent_streams-6.txt','review_race-6.txt','crash6e.txt','readback6.txt','soak6.txt',
             'idle-soak6.txt','recovery_many-6.txt','engineering_report-6.txt','platform_report-6.txt',
             'controlled_report-6.txt','live_report-6.txt','replay_stress-6.txt','bench-6.txt','board-6.txt',
             'guard6e.txt','governance6e.txt']+['verify-'+name+'6e.txt' for name in ['smoke','trace','early','late','cancel']]:
    passed(file)
checks=report('crash-10000.json')
assert checks['processExits']==sum(checks['sites'].values())==10000 and len(checks['sites'])==34
for w in checks['checks']:
    assert w['integrity']=='ok'
    del w['sites']
soak=report('soak6.json')
read=report('soak6.readback.json')
assert soak['seconds']==900 and soak['blocks']==read['blocks']==2304000 and read['allSha256']
final=report('idle-soak6.json')
busy=report('release-soak6.json')
assert busy['engine']==final['engine'] and busy['cli']==final['cli']
assert final['engine']==sha('dist/next-forge.exe') and final['cli']==sha('dist/forge.exe')
runs=report('dist/证据样本/四线施工.json')
assert runs['reader']==final['cli']
totals={k:sum(w[k] for w in runs['workers']) for k in ['records','requests','completed','completeIndex','calls','gateDecisions','reviewCalls','streams','laggedStreams','missedBytes']}
totals.update({k:sum(w['usage'][k] for w in runs['workers']) for k in ['input','output','cached','uncached']})
assert totals['input']==totals['cached']+totals['uncached']
for name in ['burst','quota']:
    proof=report('stream-'+name+'.json')
    assert proof['markers']['collected']==proof['markers']['received']
    assert proof['status']==('matched' if name=='burst' else 'delta_limit')
data=dict(version='0.5.0',platform='Windows x64',core=sha('dist/engine/bin/codex.exe'),coreProfile='dev',
          parallelRealWorkers=totals,soakDevelopment=soak,soakReadback=read,soakRelease=final,soakWhileLinking=busy,abruptExit=checks,
          hostRestart=report('restart6.json'),reviewVersionPairs=report('review6.json'),
          parallelLocalCodex=report('streams6.json'),localCodex=[report('stream-burst.json'),report('stream-quota.json')])
s=json.dumps(data,indent=2,ensure_ascii=False)
assert not re.search(r'(?i)(users\\|[a-z]:\\\\|authorization|bearer |sk-|threadid|call_id|password|arguments|prompt|aggregatedoutput)',s)
(root/'dist/证据样本/运行质量.json').write_text(s,encoding='utf8')
print('PASS aggregate evidence',totals)

