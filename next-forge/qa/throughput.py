"""Transport soak. Real engine, Windows jobs, bounded producers, independent CLI reader."""
from pathlib import Path
from forge_test import Test,key,root
import os,subprocess,shutil,sqlite3,json,math,time,hashlib,argparse
from concurrent.futures import ThreadPoolExecutor
p=argparse.ArgumentParser()
p.add_argument('--mixed',action='store_true')
p.add_argument('--controls',action='store_true')
p.add_argument('--seconds',type=int,default=8)
p.add_argument('--jobs',type=int,default=32)
p.add_argument('--scratch',type=Path,default=root/'qa-results')
p.add_argument('--output',type=Path,default=root/'soak.json')
args=p.parse_args()
n=args.jobs
mixed=args.mixed
if mixed:args.controls=True
interval=(args.seconds-5)*1000//3 if mixed else 2450
assert 1<=n<=32 and 1<=args.seconds<=3600
rate=80
size=8192
# Python 3.12 time.time_ns on Windows quantizes this clock to 15.625 ms.
# Use the same precise FILETIME source as the Rust producer and host.
import ctypes
filetime=ctypes.WinDLL('kernel32').GetSystemTimePreciseAsFileTime
filetime.argtypes=[ctypes.POINTER(ctypes.c_uint64)]
filetime.restype=None
def now():
    ts=ctypes.c_uint64()
    filetime(ctypes.byref(ts))
    return ts.value//10000-11644473600000
def stats(numbers):
    a=sorted(numbers)
    return dict(count=len(a),p50=a[math.ceil(len(a)*.5)-1],p95=a[math.ceil(len(a)*.95)-1],p99=a[math.ceil(len(a)*.99)-1],max=a[-1])
def sha(path):
    with path.open('rb') as f:return hashlib.file_digest(f,'sha256').hexdigest()
directory=args.scratch/('next-forge-soak-'+key())
from test_files import prepare
prepare(directory,{Path(n).name:root/'target/release'/n for n in ('forge.exe','next-forge.exe','examples/io_relay.exe')})
home=directory/'home';home.mkdir()
assert shutil.disk_usage(directory).free>n*args.seconds*rate*size+2*(1<<30)
(home/'relay.test').touch()
def client():
    return Test(folder=directory,NEXT_FORGE_CODEX=str(directory/'io_relay.exe'),NEXT_FORGE_PARALLEL=str(n),NEXT_FORGE_WARN_MIB='1048576' if mixed else '1024')
def controls(ids,start):
    t0=start+1100
    result={}
    def receive(target):
        pending=[]
        with client() as monitor:
            while True:
                pending=[dict(id=a['id'],op=op) for op,a in list(result.items()) if 'submitted' in a and 'polled' not in a]
                if not pending:
                    if len(result)==target and all('polled' in a for a in result.values()):break
                    assert now()-t0<(args.seconds+12)*1000
                    time.sleep(.02);continue
                out=monitor.rpc('controls',items=pending)['items']
                received=now()
                assert len(out)==len(pending)
                for query,answer in zip(pending,out):
                    entry=result[query['op']]
                    assert received-entry['start']<5000,entry
                    assert answer['id']==query['id'] and answer['op']==query['op']
                    assert answer['kind']==entry['kind'] and answer['state'] in ('pending','sending','ack')
                    if answer['state']=='ack':entry['polled']=received
                time.sleep(.005)
    with client() as ctrl, ThreadPoolExecutor(max_workers=1) as observers:
        reader=observers.submit(receive,len(ids)*4)
        r=ctrl.rpc
        for wave in range(4):
            time.sleep(max(0,(t0+wave*interval-now())/1000))
            for i,w in enumerate(ids):
                turn='t-'+w
                cancel=wave==3 and i%4==0
                kind='cancel' if cancel else 'steer'
                if wave==0:r('cancel',w,turn='stale',rev=1,fail=True)
                op=key()
                params=dict(turn=turn,rev=1,op=op)
                if not cancel:params['prompt']=op
                row=result[op]=dict(id=w,kind=kind,start=now())
                original=r(kind,w,**params)
                row['submitted']=now()
                assert original==r(kind,w,**params)
                if cancel:
                    r('cancel',w,turn=turn,rev=1,fail=True)
                    r('steer',w,rev=1,turn=turn,prompt='late',fail=True)
            while any('polled' not in entry for entry in result.values()):
                if reader.done():reader.result()
                time.sleep(.005)
        reader.result()
        first=next(iter(result))
        assert r('control',ids[0],op=first,stateOnly=True)['input'] is None
        r('controls',items=[],fail=True)
        r('controls',items=[dict(id=ids[0],op=first)]*129,fail=True)
        r('controls',items=[dict(id='another-work',op=first)],fail=True)
    return result
with ThreadPoolExecutor(max_workers=1) as pool, client() as op, client() as reader,client() as slow:
    r=op.rpc
    r('pause')
    ids=[op.lab() for _ in range(n)]
    r('resume')
    deadline=time.monotonic()+60
    while True:
        works=r('state')['works']
        errors=[w for w in works if w['status'] not in ['starting','running','queued']]
        if errors:raise RuntimeError(r('get',errors[0]['id'])['error'])
        if all(w['status']=='running' for w in works):break
        assert time.monotonic()<deadline
        time.sleep(.1)
    start=now()+800
    if args.controls:assert args.seconds>=14
    stopped=set(ids[::4]) if args.controls else set()
    future=pool.submit(controls,ids,start) if args.controls else None
    props=dict(start=start,seconds=args.seconds,hz=rate,size=size,controls=args.controls)
    (home/'start.tmp').write_text(json.dumps(props),encoding='utf8')
    (home/'start.tmp').rename(home/'release.json')
    print('READY',len(ids),props,flush=True)
    seen={};latencies=[];finished=set();cursor=0;step=0;peaks=[]
    slowSeen=set();slowCursor=0;due=0;warnings=[];health=[]
    t0=time.monotonic()
    while len(finished)<n:
        results=reader.rpc('pulse',after=cursor,limit=500)
        received=now()
        for e in results['events']:
            assert e['seq']>cursor and e['id'] in ids
            if e['kind']=='item/mcpToolCall/progress':
                seen[e['seq']]=received
                latencies.append(received-e['at'])
            if e['kind']=='storage.warning':warnings.append(e['id'])
            if e['kind']=='work.end':finished.add(e['id'])
            if e['kind']=='work.error':raise RuntimeError(r('get',e['id'])['error'])
        cursor=results['cursor']
        elapsed=time.monotonic()-t0
        if mixed and elapsed>=due:
            due=elapsed+2.5
            x=slow.rpc('pulse',after=slowCursor,limit=400)
            slowSeen.update(e['seq'] for e in x['events'] if e['kind']=='item/mcpToolCall/progress')
            slowCursor=x['cursor']
            health.append(slow.rpc('health'))
        if elapsed>=step+15 and latencies:
            step+=15
            storage=sum(f.stat().st_size for f in home.glob('forge.db*'))
            print('PROGRESS',step,stats(latencies),'bytes',storage,flush=True)
            peaks.append(storage)
        assert elapsed<args.seconds+120
        if not results['more']:time.sleep(.025)
    end=now()
    if mixed:
        while slowCursor<cursor:
            x=slow.rpc('pulse',after=slowCursor,limit=400)
            assert x['cursor']>slowCursor
            slowSeen.update(e['seq'] for e in x['events'] if e['kind']=='item/mcpToolCall/progress')
            slowCursor=x['cursor']
        assert slowSeen==set(seen)
        assert sorted(warnings)==sorted(ids),(len(warnings),n)
        valid=[x for x in health if x and x.get('fresh') and x['low']]
        assert len(valid)>=len(health)-1 and valid
        for x in valid:
            for name in ('inbound','delivery'):assert x[name]['used']<=x[name]['peak']<=x[name]['limit']
    actual=future.result() if future else {}
    assert (n-len(stopped))*args.seconds<=len(seen)<=args.seconds*n
    print('DRAINED',end-start,stats(latencies),flush=True)
    db=sqlite3.connect((home/'forge.db').as_uri()+'?mode=ro',uri=True)
    buckets={};captures=[];sent=[];markers={i:set() for i in ids}
    for seq,w,body in db.execute("select seq,work,body from events indexed by pulse where kind not in ('item/commandExecution/outputDelta','item/agentMessage/delta','item/plan/delta','files.activity','turn/diff/updated') and kind='item/mcpToolCall/progress'"):
        event=json.loads(body)
        markers[w].add(event['payload']['message'])
        captures.append(seen[seq]-event['captured'])
        sent.append(seen[seq]-event['payload']['sent'])
        slot=int(event['payload']['message'].split('-')[1])//15
        buckets.setdefault(slot,[]).append(captures[-1])
    for w,m in markers.items():
        assert m=={f'probe-{i}' for i in range(len(m))} and len(m)>0
        assert len(m)==args.seconds or w in stopped
    assert min(captures)>=0 and min(sent)>=0
    count=db.execute("select count(*) from output_blocks").fetchone()[0]
    total=0
    commands={w:[] for w in ids}
    for w in ids:commands[w]=[(op,a) for op,a in actual.items() if a['id']==w]
    producer_lag=[]
    for w,body in db.execute("select work,body from events where kind='item/completed'"):
        receipt=json.loads(body)['outputReceipt']
        measured=json.loads((home/'work'/w/'expected.json').read_text())
        producer_lag.append(measured['lagMax'])
        assert receipt['captured']==measured['source'] and receipt['redacted']==0
        blocks=measured['source']['chunks']
        total+=blocks
        assert measured['source']['bytes']==size*blocks
        assert 0<blocks<=rate*args.seconds and (blocks==rate*args.seconds or w in stopped)
        assert len(measured['controls'])==len(commands[w])
        for got,(op,a) in zip(measured['controls'],commands[w]):
            assert got['kind']==a['kind'] and (got['kind']=='cancel' or got['tag']==op)
            a['at']=got['at']
    assert count==total
    if actual:
        recorded={}
        for w,at,body in db.execute("SELECT work,at,body FROM events WHERE kind='control.receipt'"):
            event=json.loads(body);op=event['op']
            assert op not in recorded and actual[op]['id']==w and event['state']=='ack'
            recorded[op]=at
            actual[op]['receipt']=at
        assert set(recorded)==set(actual)
        for a in actual.values():
            assert a['start']<=a['at']<=a['receipt']<=a['polled'],{k:a[k] for k in ['start','at','receipt','polled']}
    assert db.execute("select count(*) from events where kind='item/completed'").fetchone()[0]==n
    assert all(w['status']==('stopped' if w['id'] in stopped else 'done') for w in r('state')['works'])
    stored=sum(f.stat().st_size for f in home.glob('forge.db*'))
    report=dict(clock='GetSystemTimePreciseAsFileTime',jobs=n,seconds=args.seconds,blocks=count,bytes=count*size,dbAndWalBytes=stored,
        captureMs=stats(captures),producerMs=stats(sent),elapsedMs=end-start,readerPollMs=25,perProducerMaxLagMs=stats(producer_lag),
        engine=sha(directory/'next-forge.exe'),cli=sha(directory/'forge.exe'),fixture=sha(directory/'io_relay.exe'))
    if actual:
        report['batchPollMs']=5
        report['controls']={kind:{k+'Ms':stats([a[k]-a['start'] for a in actual.values() if a['kind']==kind]) for k in ['submitted','at','receipt','polled']} for kind in ['steer','cancel']}
        report['controlChecks']=dict(staleRejected=n,replayNoDuplicate=len(actual),lateRejected=len(stopped),secondCancelRejected=len(stopped))
    if mixed:
        report['mixed']=dict(intervalMs=interval,warningCount=len(warnings),warningThreshold=valid[-1]['warningThreshold'],
            healthSamples=len(health),freshLow=len(valid),slowPollMs=2500,slowProbes=len(slowSeen),
            inbound=valid[-1]['inbound'],delivery=valid[-1]['delivery'],firstCancelMs=min(a['at']-start for a in actual.values() if a['kind']=='cancel'))
        report['windows']=[dict(start=n*15,**stats(buckets[n]),above1s=sum(v>1000 for v in buckets[n])) for n in sorted(buckets)]
        report['mixed']['timing']=valid[-1]['timing']
        report['mixed']['wal']=valid[-1]['wal']
        report['mixed']['maxWalBytes']=max(v['wal']['bytes'] or 0 for v in valid)
        assert valid[-1]['wal']['strategy']=='inline'
        assert valid[-1]['timing']['commit']['count']>0
        (args.output.with_suffix('.diagnostics.json')).write_text(json.dumps([{k:v[k] for k in ['sampled','inbound','delivery','wal','timing']} for v in valid],indent=2))
        assert report['mixed']['firstCancelMs']>=(args.seconds-5)*1000
        assert total>=n*(args.seconds-5)*rate
    args.output.write_text(json.dumps(report,indent=2),encoding='utf8')
    print('MEASURED',report,flush=True)
    assert report['captureMs']['p95']<=250 and report['captureMs']['p99']<=1000
    if mixed:assert report['controls']['cancel']['submittedMs']['p99']<=200
    for metrics in report.get('controls',{}).values():
        for key in ('receiptMs','polledMs'):
            assert metrics[key]['p95']<=250 and metrics[key]['p99']<=1000
    print('PASS loads, delivery hashes, probe sequences, second-client latency',flush=True)

