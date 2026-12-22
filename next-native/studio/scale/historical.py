"""Replay the private archive without modifying the original. Retain only evidence."""
from pathlib import Path
import os, sys, shutil

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here.parents[1] / "qa"))
from test_lifecycle import Run, recover


def regression(run, archive):
    original = Path(os.environ.get("NEXT_ORIGINAL", here.parents[2]/"next-native")).resolve()
    dst = run.work/"historical/isolated"
    dst.mkdir(parents=True)
    (dst/"snapshots").mkdir()
    for name in ["004-00034.nx","047-00171.nx"]:
        shutil.copyfile(archive/"snapshots"/name, dst/"snapshots"/name)
    shutil.copytree(archive/"objects",dst/"objects")
    shutil.copyfile(archive/"stock.json",dst/"stock.json")
    (dst/"documents").mkdir()
    (dst/"writer.lock").touch()
    env = dict(run.env(), PAGING="1", ATLAS_PROBE=str(dst))
    run.command([sys.executable,here/"instrument.py","trial"],"instrument.log",env=env)
    handoff = (original/"studio/endurance/qa/soak/handoff.rs").read_text(encoding="utf8")
    handoff = handoff.replace("transaction(home,|b|b.reserve(home,Request{","board::reserve_checked(home,Request{").replace("trigger:None}));","trigger:None},Ok);")
    handoff = handoff.replace("transaction(home,|b|b.record(home,ticket,&output))?","board::commit_reply(home,scope,ticket,&output)?")
    before = 'fs::File::create(root.join(if patched'
    if before not in handoff:
        raise RuntimeError("handoff evidence destination changed")
    handoff = handoff.replace(before, 'fs::File::create_new(PathBuf::from(std::env::var_os("NEXT_EVIDENCE").unwrap()).join(if patched')
    with (run.work/"trial/studio/src/agent.rs").open("a",encoding="utf8") as f:
        f.write("\n"+(here/"historical.rs").read_text(encoding="utf8")+"\n"+handoff)
    run.command(["cargo","test","--offline","--locked","--release","atlas_","--","--test-threads=1"],
                "regress.log",env=env,cwd=run.work/"trial/studio")
    for name in ("read-after.csv","atlas.csv","repaired.csv"):
        if not (run.output/name).stat().st_size:
            raise RuntimeError(f"missing evidence {name}")


if __name__ == "__main__":
    recover()
    archive = Path(sys.argv[1]).resolve(strict=True)
    output = (Path(os.environ["LAB"])/"historical/isolated").absolute()
    if output.resolve().is_relative_to(archive):
        sys.exit("choose a lab outside the source archive")
    output.mkdir(exist_ok=False,parents=True)
    with Run(output, suite="historical") as run:
        regression(run, archive)
    print(output)
