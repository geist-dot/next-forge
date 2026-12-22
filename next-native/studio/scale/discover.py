"""Controller discovery, including rename, notification overflow fallback and forced resync."""
from pathlib import Path
import tempfile,time,sys,struct,subprocess as sp,json
sys.path.insert(0,str(Path(__file__).parents[1]/"qa"))
from controller import Controller
with tempfile.TemporaryDirectory(prefix="next-watch-") as d:
    root=Path(d)
    host=sp.Popen([sys.argv[1],"host",root],stdin=sp.PIPE,stdout=sp.PIPE)
    retired=["t-"+str(i) for i in range(1200)]
    for k in retired:
        (root/(k+".nxl")).touch()
    watch=Controller(root,host,retired)
    try:
        assert watch.changes.pending
        assert not list(watch.poll())
        for i in range(1000):
            assert not list(watch.poll())
        assert watch.full_scans==1
        expected={}
        for k in range(4):
            ticket="t-run-"+str(k)
            expected[ticket]=0
            p=root/(ticket+'.nxl')
            if k%2:
                tmp=root/"new.tmp"
                tmp.touch()
                tmp.rename(p)
            with p.open("wb") as f:
                for n in range(1,334):f.write(struct.pack("<4Q",n,n,n,3))
            (root/(ticket+".metrics.json")).touch()
        start=time.monotonic()
        while len(watch.retired)<1204:
            for k,n,*rest in watch.poll():
                assert n==expected[k]+1
                expected[k]=n
            assert time.monotonic()-start<2
        assert sum(expected.values())==1332 and watch.full_scans==1
        # Exercise the overflow reconciliation path with many unrelated new files.
        for i in range(900):
            (root/("noise-file-"+str(i))).touch()
        (root/"t-reconcile.nxl").write_bytes(struct.pack("<4Q",1,1,1,1))
        rows=list(watch.poll())
        rows.extend(watch.poll(force=True))
        assert len(rows)==1 and rows[0][0]=="t-reconcile"
        print(json.dumps(dict(history=1200,idlePolls=1000,idleRescans=0,events=sum(expected.values()),scanCount=watch.full_scans,reconciled=True)))
    finally:
        watch.close()
        host.stdin.close()
        host.wait(timeout=5)
