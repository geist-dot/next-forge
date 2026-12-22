"""Build the release evidence from recorded outcomes without session bodies."""
from pathlib import Path
import json, hashlib, re
root=Path(__file__).resolve().parents[1]
def doc(name):return json.loads((root/name).read_text(encoding='utf8'))
def sha(name):
    with (root/name).open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def log(name):
    return (root/(name+'.txt')).read_text(encoding='utf-8-sig')
def passed(name):
    s=log(name)
    assert 'PASS' in s and 'Traceback' not in s,name
for name in ['assurance-7e','noarchive-7e','board-7e','guard7e','governance7e','web7','bench-7e','recovery_many-7e',
    'replay_stress-7e','review_race-7e','engineering_report-7e','live_report-7e','platform_report-7e','controlled_report-7e',
    'crash7','ctrl7f','read7f','readload7']+['verify-'+case+'7e' for case in ['smoke','trace','early','late','cancel']]:
    passed(name)
assert 'ALL PASS 22' in log('verify-smoke7e')
assert all(f'ok. {n} passed; 0 failed' in log('test7e') for n in [49,2,1])
assert 'Finished' in log('lint7e') and 'error:' not in log('lint7e')
binaries={x:sha('dist/'+x) for x in ['forge.exe','next-forge.exe','engine/bin/codex.exe']}
assert binaries['engine/bin/codex.exe'].upper() in log('rebuild7')
real=doc('dist/证据样本/四线施工-0.6复核.json')
assert real['reader']==binaries['forge.exe'] and real['workers']==doc('dist/证据样本/四线施工.json')['workers']
archives=[]
for style in ['burst','budget','quota']:
    passed('capture7e-'+style)
    data=doc('capture7-'+style+'.json')
    assert 'PASS '+style+' '+str(data['archive']['bytes'])+' read ms '+str(data['readMs']) in log('capture7e-'+style)
    assert all(data[k] for k in ['allBytesChecked','modifiedDataRejected','wrongScopeRejected','followCleared'])
    assert (style=='budget')==(data['archive']['state']=='budget')
    assert style=='budget' or data['archive']['sha256']==data['sourceSha']
    archives.append(data)
def load(tag):
    trial=doc(tag+'.json')
    read=doc(tag+'.readback.json')
    assert read['allSha256'] and read['allSequences'] and all(read[k]==trial[k] for k in ['jobs','blocks','bytes'])
    assert trial['engine']==binaries['next-forge.exe'] and trial['cli']==binaries['forge.exe']
    assert trial['clock']=='GetSystemTimePreciseAsFileTime' and trial['jobs']==32
    trial['independentReadback']=read
    trial['progressWithinTarget']=trial['captureMs']['p95']<=250 and trial['captureMs']['p99']<=1000
    return trial
control=load('ctrl7f')
assert control['controlChecks']==dict(staleRejected=32,replayNoDuplicate=128,lateRejected=8,secondCancelRejected=8)
crash=doc('crash-060-10000.json')
assert crash['processExits']==sum(crash['sites'].values())==10000 and len(crash['sites'])==34
assert all(group['integrity']=='ok' for group in crash['checks'])
before=doc('ctrl7.json')
historical={k:before[k] for k in ['jobs','seconds','engine','cli','captureMs','controls']}
historical['clock']='Python 3.12 GetSystemTimeAsFileTime, coarse'
historical['controlTargetMet']=False
report=dict(version='0.6.0',binaries=binaries,archives=archives,releaseCheck=doc('assurance7.json'),
    beforeSchedulingChange=historical,controls=control,continuous=load('load7'),interrupted=crash,
    restart=doc('restart7.json'),reviewRace=doc('review7.json'))
text=json.dumps(report,indent=2,ensure_ascii=False)
assert not re.search(r'(?i)users\\|[a-z]:\\\\|authorization|bearer |sk-|threadid|call_id|password|arguments|prompt|aggregatedoutput',text)
(root/'dist/证据样本/归档与并发.json').write_text(text,encoding='utf8')
print('PASS archived measurements, real replay, build hashes, crash, command and load receipts')

