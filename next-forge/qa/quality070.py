"""Release evidence. Consume only independently verified runs pinned to the packaged binaries."""
import re,json,hashlib,ast,csv,sys
from pathlib import Path
from blind_score import read,score
root=Path(__file__).resolve().parents[1]
def load(n):return json.loads((root/n).read_bytes())
def sha(n):
    with (root/n).open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
def log(tag):return (root/(tag+'.txt')).read_text(encoding='utf-8-sig')
for name in ['smoke','trace','early','late','cancel','guard','governance','assurance','budget','burst','quota','race','many',
             'scope','proof','matrix','four','replay','blind','bench','board','web','offline','platform_report','controlled_report','live_report']:
    info=log('verify-'+name+'8')
    assert 'PASS' in info and 'Traceback' not in info,name
assert 'ALL PASS 22' in log('verify-smoke8')
assert all(f'ok. {n} passed; 0 failed' in log('test8d') for n in [52,2,1])
assert 'Finished' in log('lint8d') and 'error:' not in log('lint8d')
binaries={x:sha('dist/'+x) for x in ['forge.exe','next-forge.exe','engine/bin/codex.exe']}
host,cli=binaries['next-forge.exe'],binaries['forge.exe']
assert binaries['engine/bin/codex.exe']=='9e8087678adade71139a91b13a97a7e7ba7dad5f69fdcf6fc6387f52d50936ae'
blind=load('blind8-score.json')
assert blind==score(*read())
assert sha('qa/corpus/cases.json')==blind['input'] and sha('qa/corpus/truth.json')==blind['labels']
real=load('dist/证据样本/四线施工-0.7复核.json')
assert real['reader']==cli and real['workers']==load('dist/证据样本/四线施工-0.6复核.json')['workers']
author=load('author8.json')
assert author['reader']==cli and author['proofVerified'] and author['verifiedBytes']==author['sourceBytes']
assert author['calls']==author['gates'] and author['completed']==author['requests']
replay=load('blind8-replay.json')
assert replay['cli']==cli and replay['cases']==blind['cases']
assert replay['counts']['jointVeto']+replay['counts']['policyDenialFixture']==blind['channels']['pre']['tp']
assert replay['counts']['oldVersionBlocked']==blind['revisions']
crash=load('crash-070-10000.json')
assert 'PASS 10000' in log('fault8') and sum(crash['sites'].values())==10000 and len(crash['sites'])==34
assert all(a['integrity']=='ok' for a in crash['checks'])
archive=[]
for mode in ['quota','burst','budget']:
    a=load('capture8-'+mode+'.json')
    assert all(a[k] for k in ['allBytesChecked','modifiedDataRejected','wrongScopeRejected','followCleared'])
    assert (a['archive']['state']=='budget')==(mode=='budget')
    assert mode=='budget' or a['archive']['sha256']==a['sourceSha']
    archive.append(a)
matrix=load('matrix8.json')
assert len(matrix['truncatedTailGapMs'])==8 and len(matrix['visibleMs'])==100 and matrix['within5s']>=99
proof=load('scoped-proof8.json')
assert len(proof)==2 and proof[0]['scopeSha256']==proof[1]['scopeSha256']
if '--preflight' in sys.argv:
    print('PASS preflight');sys.exit(0)
def trial(tag):
    m=load(tag+'.json')
    r=load(tag+'.readback.json')
    assert r['allSha256'] and r['allSequences'] and all(r[k]==m[k] for k in ['jobs','blocks','bytes'])
    assert host==m['engine'] and cli==m['cli'] and sha('target/release/examples/io_relay.exe')==m['fixture']
    assert m['jobs']==32 and m['captureMs']['count']==m['mixed']['slowProbes']
    assert m['mixed']['warningCount']==32
    assert m['controlChecks']==dict(staleRejected=32,replayNoDuplicate=128,lateRejected=8,secondCancelRejected=8)
    assert m['mixed']['firstCancelMs']>=(m['seconds']-5)*1000
    m['independentReadback']=r
    def meets(o):return o['p95']<=250 and o['p99']<=1000
    m['progressWithinTarget']=meets(m['captureMs'])
    m['controlWithinTarget']=all(meets(t[k]) for t in m['controls'].values() for k in ['receiptMs','polledMs']) and m['controls']['cancel']['submittedMs']['p99']<=200
    return m
mixed=trial('soak8')
assert mixed['seconds']==905 and mixed['bytes']>=900*20*(1<<20)
progress=[dict(seconds=int(a),**ast.literal_eval(b)) for a,b in re.findall(r"PROGRESS (\d+) (\{[^{}]+\}) bytes",log('soak8'))]
assert len(progress)>=60
samples=[{k:int(v) for k,v in row.items()} for row in csv.DictReader((root/'soak8.samples.csv').open())]
probe=dict(fromMs=samples[0]['ms'],throughMs=samples[-1]['ms'],count=len(samples),
    maxReadMs=max(x['readMs'] for x in samples),maxLatestMarkerAgeMs=max(x['delayMs'] for x in samples))
report=dict(version='0.7.0',binaries=binaries,archives=archive,proof=proof,scope=load('scope8.json'),recovery=matrix,
    simultaneousRecovery=load('restart8.json'),interruptions=crash,releaseCheck=load('assurance8.json'),author=author,
    reviewRace=load('review8.json'),semantic=blind,inboxReplay=replay,mixed=mixed,cumulative=progress,
    ingress=load('soak8.ingress.json'),partialReadOnlyDiagnostics=probe,short=trial('probe8b'))
txt=json.dumps(report,indent=2,ensure_ascii=False)
assert not re.search(r'(?i)users\\|[a-z]:\\\\|authorization|bearer |sk-|threadid|call_id|password|arguments|prompt|aggregatedoutput',txt)
(root/'dist/证据样本/范围与复审.json').write_text(txt,encoding='utf8')
print('PASS checked claims',mixed['progressWithinTarget'],mixed['controlWithinTarget'],probe)
