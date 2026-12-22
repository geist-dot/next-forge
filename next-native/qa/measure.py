"""Offline second reader for next-load. All time values in microseconds unless noted."""
import csv,sys,json,math,hashlib,struct,re
from pathlib import Path
from codex_loopback import blocks

def quant(data):
    v=sorted(data)
    if not v:return {}
    return dict(n=len(v),p50=v[math.ceil(len(v)*.5)-1],p95=v[math.ceil(len(v)*.95)-1],
        p99=v[math.ceil(len(v)*.99)-1],p999=v[math.ceil(len(v)*.999)-1],
        maximum=v[-1],over1s=sum(x>1_000_000 for x in v))

def verify(path,index,count):
    # An independent implementation, separate block framing from payload boundaries.
    actual=hashlib.sha256()
    expected=hashlib.sha256()
    size=0
    for b in blocks(path):
        actual.update(b)
        size+=len(b)
    tail=struct.pack('<Q',index)+bytes([33+index])*(8192-16)
    for i in range(count):
        expected.update(struct.pack('<Q',i))
        expected.update(tail)
    assert actual.digest()==expected.digest() and size==8192*count
    return actual.hexdigest()

def measure(root):
    log=root.with_suffix('.txt').read_text(encoding='utf-8-sig')
    assert 'PASS elapsed_us=' in log
    lanes,seconds,hz,stall,t0=map(int,re.search(r'START lanes=(\d+) seconds=(\d+) blocks_per_sec=(\d+) stall_ms=(\d+) start_us=(\d+)',log).groups())
    elapsed,total=map(int,re.search(r'PASS elapsed_us=(\d+) bytes=(\d+)',log).groups())
    assert total==lanes*hz*seconds*8192
    trace=(root/'stall.csv')
    pause=tuple(map(int,trace.read_text().strip().split(','))) if stall else (0,0)
    assert pause[1]-pause[0]>=stall*1000
    samples={i:{'Progress':[],'Ack':[]} for i in range(lanes)}
    with (root/'events.csv').open(encoding='ascii') as f:
        for row in csv.DictReader(f):
            lane,kind,idx=int(row['lane']),row['kind'],int(row['id'])
            due,born,got,end,slow=map(int,[row[k] for k in ('due_us','source_us','captured_us','seen_us','slow_us')])
            assert t0<=due<=born<=got<=min(end,slow)
            a=samples[lane][kind]
            assert idx==len(a)+(kind=='Ack')
            if kind=='Progress':assert due==t0+idx*50000
            a.append((due,born,got,end,slow))
    sums=[]
    for i,s in samples.items():
        assert len(s['Progress'])==seconds*20 and len(s['Ack'])==seconds*2
        sums.append(verify(root/f'lane-{i}.nx',i,seconds*hz))
    def summary(ids):
        p=[r for i in ids for r in samples[i]['Progress']]
        a=[r for i in ids for r in samples[i]['Ack']]
        # contiguous 15 s at every 50 ms source interval, all lanes
        flags=[sum(samples[i]['Progress'][j][3]-samples[i]['Progress'][j][0]>1_000_000 for i in ids) for j in range(seconds*20)]
        width=min(len(flags),300)
        win=sum(flags[:width]);worst=win
        for j in range(width,len(flags)):
            win+=flags[j]-flags[j-width];worst=max(win,worst)
        return dict(capturedToVisible=quant(x[3]-x[2] for x in p),
            sentToVisible=quant(x[3]-x[1] for x in p),scheduledToVisible=quant(x[3]-x[0] for x in p),
            controlToWorker=quant(x[1]-x[0] for x in a),controlRoundtrip=quant(x[3]-x[0] for x in a),
            duringStall=quant(x[3]-x[0] for x in p if pause[0]<=x[0]<pause[1]),
            controlDuringStall=quant(x[3]-x[0] for x in a if pause[0]<=x[0]<pause[1]),
            worst15sAbove1s=worst,windowSamples=len(ids)*width)
    return dict(lanes=lanes,plannedSeconds=seconds,elapsedUs=elapsed,rawBytes=total,
        MiBps=round(total/2**20/(elapsed/1e6),4),stallUs=pause[1]-pause[0],
        totals=summary(list(samples)),others=summary(list(samples)[1:]) if lanes>1 else {},
        byLane=[summary([i]) for i in samples],sha256=sums)
if __name__=='__main__':
    d=Path(sys.argv[1])
    data={}
    for name in sys.argv[2:]:
        result=measure(d/name)
        data[name]=result
        print(name,result['MiBps'],result['totals']['scheduledToVisible'],result['totals']['controlRoundtrip'],flush=True)
    data['executableSHA256']=hashlib.sha256((d/'next-load.exe').read_bytes()).hexdigest()
    with (d/'measured.json').open('x',encoding='utf8') as f:json.dump(data,f,ensure_ascii=False,indent=2)
