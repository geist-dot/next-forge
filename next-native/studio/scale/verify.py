"""Read-amplification and content parity, using the released binary on throwaway snapshots."""
from pathlib import Path
import os, subprocess as sp, sys,tempfile,json,shutil,hashlib
exe=Path(sys.argv[1]).resolve()
source=Path(os.environ["LAB"])/"fixture"
def cli(*args):
    return json.loads(sp.run([exe,*args],capture_output=True,check=True,timeout=60).stdout)
items=json.loads((source/'zero.db').read_bytes()[40:])["items"]
out={}
for s in ['x1','x10','x100']:
    with tempfile.TemporaryDirectory(dir=source.parent) as d:
        home=Path(d)/'store'
        cli("init",home)
        for i in items.values():
            k=i['data']['sha']
            shutil.copyfile(source/'objects'/k,home/'objects'/k)
        shutil.copyfile(source/(s+'.db'),home/'board.nx')
        size=cli("storage",home,"liveA")
        prior=cli("context",home,"A","liveA")
        assert cli("partition",home)["changed"]
        placement=cli("storage",home,"liveA")
        active=cli("context",home,"A","liveA")
        assert prior==active
        assert not cli("partition",home)["changed"]
        out[s]=dict(snapshot=size['rootBytes'],**placement,identical=True)
print(json.dumps(out,indent=2))
