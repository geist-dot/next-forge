"""Run the whole local scale comparison. The positional path only retains evidence."""
from pathlib import Path
import json, os, shutil, subprocess, sys

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here.parents[1] / "qa"))
from test_lifecycle import Run, recover

main = "cold:40:1,blank:60:1,tiny:60:1,short:60:1,normal:60:1,daily16:48:1,zero:36:1,x1:32:1,x10:24:1,x100:20:1,zero:12:4,x1:12:4,x10:8:4,x100:5:4"
small = "blank:80:1,tiny:80:1,short:80:1,normal:80:1,daily16:64:1"


def reproduce(run):
    lab, output = run.work, run.output
    original = Path(os.environ.get("NEXT_ORIGINAL", here.parents[2] / "next-native")).resolve()
    env = dict(run.env(), NEXT_ORIGINAL=str(original))
    env.pop("STABLE", None)
    shutil.copytree(original / "studio/endurance/Atlas", lab / "Atlas")

    def build(arm):
        run.command([sys.executable, here / "instrument.py", arm], arm+"-instrument.log", env=env)
        cmd = ["cargo","test","--no-run","--release","--offline","--locked",
               "--target-dir",lab/("target-"+arm),"--message-format=json"]
        with (output/(arm+"-compiler.jsonl")).open("xb") as compiler, (output/(arm+"-build.log")).open("xb") as log:
            run.lease.run(cmd,cwd=lab/arm/"studio",env=env,stdout=compiler,stderr=log,check=True)
        with (output/(arm+"-compiler.jsonl")).open("rb") as source:
            path = next(m["executable"] for m in map(json.loads,source)
                        if m.get("executable") and m["profile"]["test"])
        shutil.copyfile(path, lab/(arm+".exe"))

    def probe(arm,test,tag,cases="",stable=False):
        child = dict(env,TAG=tag,CASES=cases)
        if stable:
            child["STABLE"] = "1"
        log = tag+("-walk" if test=="scale_walk" else "")+".log"
        print("NEXT", arm, log, flush=True)
        run.command([lab/(arm+".exe"),"--ignored",test,"--nocapture"], log, env=child)

    for arm,label,walk,cold in [("base","before","original","stable0"),("trial","after","stable1","stable1")]:
        build(arm)
        if arm=="base":
            probe(arm,"scale_seed","seed")
        probe(arm,"scale_run",label,main)
        probe(arm,"scale_run",cold,small,True)
        probe(arm,"scale_walk",walk)
    run.command([sys.executable,here/"paired.py","base","trial","guard"],"paired.log",env=env)
    run.command(["cargo","build","--locked","--offline","--release","--target-dir",lab/"prod"],
                "production-build.log",env=env,cwd=here.parent)
    exe = lab/"prod/release/next-studio.exe"
    for script,name in [("concurrency","race"),("discover","discovery"),("verify","storage")]:
        with (output/(name+".json")).open("xb") as f, (output/(name+".log")).open("xb") as log:
            run.lease.run([sys.executable,here/(script+".py"),exe],env=env,stdout=f,stderr=log,check=True)
    run.command([sys.executable,here/"summarize.py",output],"summary.log",env=env)
    print("NEXT evidence",output,flush=True)


if __name__ == "__main__":
    if len(sys.argv)!=2:
        sys.exit("python scale/reproduce.py NEW_OUTPUT_DIRECTORY")
    recover()
    folder = Path(sys.argv[1]).absolute()
    folder.mkdir(parents=True,exist_ok=False)
    with Run(folder, suite="scale") as active:
        reproduce(active)
