"""Exercise only a disposable NEXT store. No account or model access."""
from pathlib import Path
import concurrent.futures as cf, json, subprocess as sp, tempfile, sys, struct, shutil, time, os
exe=Path(sys.argv[1]).resolve()
source=Path(os.environ["LAB"])/"fixture"
def cli(*args):
    return json.loads(sp.run([exe,*args],check=True,capture_output=True,timeout=40).stdout)
def host():
    return sp.Popen([exe,"host",home],stdin=sp.PIPE,stdout=sp.PIPE)
def send(p,cmd):
    data=json.dumps(cmd).encode()
    p.stdin.write(struct.pack("<4sII",b"NXC1",2,len(data))+data)
    p.stdin.flush()
def submit(p,cmd):
    send(p,cmd)
    tag,code,n=struct.unpack("<4sII",p.stdout.read(12))
    data=p.stdout.read(n)
    assert code==2 and tag==b"NXC1",data[:200]
    return json.loads(data)
def entry(s,k,extra=""):
    return dict(op="post",session=s,scope="live"+s,kind="fact",id=k,text=k+extra)
def writer(pair):
    s,p=pair
    for n in range(15):
        k=f"event-{s}-{n}"
        cmd=entry(s,k)
        cmd["key"]=k
        a=submit(p,[cmd])
        assert submit(p,[cmd])==a
    return submit(p,[dict(op="start",session=s,scope="live"+s,id="ticket"+s)])
with tempfile.TemporaryDirectory(prefix="next-race-",dir=source.parent) as d:
    home=Path(d)/"store"
    cli("init",home)
    shutil.copyfile(source/"x1.db",home/"board.nx")
    b=json.loads((home/"board.nx").read_bytes()[40:])
    for item in b["items"].values():
        sha=item["data"]["sha"]
        if not (home/"objects"/sha).exists():
            shutil.copyfile(source/"objects"/sha,home/"objects"/sha)
    assert cli("partition",home)["changed"]
    report={"initial":cli("storage",home,"liveA")}
    sessions="ABCD"
    workers=[host() for _ in sessions]
    try:
        with cf.ThreadPoolExecutor(4) as pool:
            list(pool.map(writer,zip(sessions,workers)))
            submit(workers[1],[dict(op="revoke",id="liveA")])
            def finish(pair):
                s,p=pair
                return submit(p,[dict(op="finish",ticket="ticket"+s,id="final"+s,text="done")])[0]["result"]["late"]
            late=list(pool.map(finish,zip(sessions,workers)))
            assert late==[True,False,False,False]
        b=cli("state",home)
        count=sum(k.startswith("event-") for k in b["items"])
        assert count==60
        report.update(hosts=4,committed=count,duplicateRequests=60,late=late)
        # Terminate only our own test host during a large atomic batch. Wait until
        # the writer has actually written at least one content-addressed object.
        p=workers[-1]
        n=sum(1 for _ in (home/"objects").iterdir())
        send(p,[entry("D",f"crash-{i}","x"*6000) for i in range(80)])
        start=time.monotonic()
        while sum(1 for _ in (home/"objects").iterdir())<=n:
            assert time.monotonic()-start<10
        p.kill()
        p.wait(timeout=10)
        recovered=cli("state",home)
        count=sum(k.startswith("crash-") for k in recovered["items"])
        assert count in (0,80)
        assert all(recovered["items"][k]==v for k,v in b["items"].items())
        report["crashBatch"]=count
        report["priorStatePreserved"]=True
        submit(workers[0],[entry("B","restart")])
        b=cli("state",home)
        checkpoint=cli("checkpoint",home)
        assert checkpoint["verified"] and b==cli("state",home)
        assert checkpoint["current"]["unusedBytes"]==0
        report.update(verified=True,packBefore=checkpoint["old"]["packBytes"],packAfter=checkpoint["current"]["packBytes"])
        print(json.dumps(report,indent=2))
    finally:
        for p in workers:
            if p.poll() is None:
                p.stdin.close()
                p.wait(timeout=10)
