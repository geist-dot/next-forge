"""Optional regression. Kill only this test's scale driver while its private Cargo build is active."""
from pathlib import Path
import json, os, subprocess as sp, sys, time

project=Path(__file__).resolve().parents[1]
result=Path(sys.argv[1]).absolute()
result.mkdir(parents=True,exist_ok=False)
env=dict(os.environ, NEXT_QA_STATE=str(result/"ledger"), NEXT_QA_RESULTS=str(result/"runs"),
         PYTHONDONTWRITEBYTECODE="1")
lab=result/"scale"
deadline=time.monotonic()+120
with (result/"driver.log").open("xb") as out:
    p=sp.Popen([sys.executable,project/"studio/scale/reproduce.py",lab],
               env=env,stdout=out,stderr=sp.STDOUT)
    try:
        while True:
            if p.poll() is not None or time.monotonic()>deadline:
                raise RuntimeError("could not detect active build")
            log=lab/"base-build.log"
            if log.exists() and b"Compiling" in log.read_bytes():
                break
            time.sleep(.04)
    finally:
        if p.poll() is None:
            p.kill()
        p.wait(timeout=20)


def sweep():
    return json.loads(sp.check_output([sys.executable,project/"qa/test_lifecycle.py"],env=env))

first=sweep()
if first["active"]:
    assert list(lab.glob(".next-work-*"))
    # The child owns its lease until the compiler has finished. Never kill by name.
    while time.monotonic()<deadline:
        time.sleep(.25)
        if not sweep()["active"]:
            break
assert sweep()==dict(active=0,pending=0,recovered=0)
summary=json.loads(next(lab.glob("cleanup-*.json")).read_text(encoding="utf8"))
assert summary["outcome"]=="interrupted" and summary["files"]>0
assert not list(lab.glob(".next-work-*")) and log.stat().st_size
data=dict(firstRecovery=first,final=summary,buildLogBytes=log.stat().st_size,
          compilerBytes=(lab/"base-compiler.jsonl").stat().st_size)
(result/"check.json").write_text(json.dumps(data,indent=2),encoding="utf8")
print(json.dumps(data))
