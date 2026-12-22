"""Read-only probe, no modification of the load database. Run after READY."""
from pathlib import Path
import time,sys,json,sqlite3,statistics
source=Path(sys.argv[1])
text=source.read_text(encoding='utf-8-sig')
d=Path(text.splitlines()[0][5:])/'home'
assert (d/'relay.test').is_file()
start=json.loads((d/'release.json').read_text())['start']
c=sqlite3.connect((d/'forge.db').as_uri()+'?mode=ro',uri=True,timeout=1)
q="select seq,at from events indexed by pulse where kind not in ('item/commandExecution/outputDelta','item/agentMessage/delta','item/plan/delta','files.activity','turn/diff/updated') and kind='item/mcpToolCall/progress' order by seq desc limit 1"
out=source.with_suffix('.samples.csv')
now=lambda:time.time_ns()//1000000
old=c.execute(q).fetchone()[0]
with out.open('x') as f:
    print('ms,seq,readMs,healthAgeMs,queueIn,queueOut,walMiB,delayMs,pulseSeq',file=f)
    while True:
        t=now()
        n=c.execute("select max(seq) from events").fetchone()[0]
        cur,at=c.execute(q).fetchone()
        ms=now()
        v=json.loads((d/'host-health.json').read_text())
        wal=d/'forge.db-wal'
        print(ms-start,n,ms-t,ms-v['sampled'],v['inbound']['used'],v['delivery']['used'],wal.stat().st_size>>20 if wal.is_file() else 0,ms-at if cur!=old else 0,cur,sep=',',file=f,flush=True)
        old=cur
        if ms-start>930000 or v['jobs']==0:break
        time.sleep(.08)
c.close()
