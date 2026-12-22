"""Independent, read-only verification of every transport soak block on disk."""
import hashlib,json,sqlite3,sys,time,zlib
from pathlib import Path
report=Path(sys.argv[1])
m=json.loads(report.read_text())
root=Path(report.with_suffix('.txt').read_text(encoding='utf-8-sig').splitlines()[0][5:])
home=root/'home'
assert root.name.startswith('next-forge-soak-') and (home/'relay.test').is_file()
db=sqlite3.connect((home/'forge.db').as_uri()+'?mode=ro',uri=True)
start=time.monotonic()
expected={w:json.loads((home/'work'/w/'expected.json').read_text())['source']
    for w, in db.execute("select id from works where status='done' or (? and status='stopped')",('controls' in m,))}
assert len(expected)==m['jobs']
digests={w:hashlib.sha256() for w in expected}
counts=dict.fromkeys(expected,0)
n=total=0
for seq,w,body,data in db.execute("select b.seq,e.work,e.body,b.data from output_blocks b cross join events e on e.seq=b.seq order by b.seq"):
    event=json.loads(body)
    meta=event['outputBlock']
    assert meta['codec'] in ('deflate','raw')
    raw=zlib.decompress(data,-15) if meta['codec']=='deflate' else data
    assert len(raw)==meta['bytes']==8192 and hashlib.sha256(raw).hexdigest()==meta['sha256'],seq
    assert raw.startswith(f"{event['thread']} {counts[w]:09} ".encode()),seq
    counts[w]+=1
    digests[w].update(raw)
    n+=1
    total+=len(raw)
    if n%500000==0:print('READ',n,flush=True)
assert n==m['blocks'] and total==m['bytes']
for w,d in digests.items():
    assert d.hexdigest()==expected[w]['sha256'] and counts[w]==expected[w]['chunks']
db.close()
out=dict(jobs=len(expected),blocks=n,bytes=total,allSha256=True,allSequences=True,elapsedMs=round(1000*(time.monotonic()-start)))
report.with_suffix('.readback.json').write_text(json.dumps(out,indent=2))
print('PASS',out)

