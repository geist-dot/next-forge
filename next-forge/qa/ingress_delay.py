"""Read timing on the producer and collector side without reading message text."""
from pathlib import Path
import sqlite3,json,sys,math
source=Path(sys.argv[1])
folder=Path(source.read_text(encoding='utf-8-sig').splitlines()[0][5:])/'home'
assert (folder/'relay.test').is_file()
epoch=json.loads((folder/'release.json').read_bytes())['start']
db=sqlite3.connect((folder/'forge.db').as_uri()+'?mode=ro',uri=True)
rows=[]
for w,at,body in db.execute("SELECT work,at,body FROM events INDEXED BY pulse WHERE kind NOT IN ('item/commandExecution/outputDelta','item/agentMessage/delta','item/plan/delta','files.activity','turn/diff/updated') AND kind='item/mcpToolCall/progress'"):
    v=json.loads(body);p=v['payload'];assert at==v['captured']
    second=int(p['message'].removeprefix('probe-'))
    rows.append((second,p['sent']-epoch-second*1000,at-p['sent']))
db.close()
def stats(col):
    a=sorted(row[col] for row in rows)
    return dict(p50=a[math.ceil(len(a)*.5)-1],p95=a[math.ceil(len(a)*.95)-1],p99=a[math.ceil(len(a)*.99)-1],max=a[-1],over1s=sum(n>1000 for n in a))
assert len(rows)==json.loads(source.with_suffix('.json').read_text())['captureMs']['count']
out=dict(markers=len(rows),scheduledToSendMs=stats(1),sendToCaptureMs=stats(2),lateSeconds=sorted({t for t,a,b in rows if a>1000 or b>1000}))
source.with_suffix('.ingress.json').write_text(json.dumps(out,indent=2))
print(out)
