"""Managed offline test entry. No changes to developer Cargo targets."""
import argparse
import os
from pathlib import Path
import sys
import uuid
from test_lifecycle import Run, recover

here = Path(__file__).resolve().parent
project = here.parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", choices=["native","core","studio","forge","recover","scale","offline"], nargs="?", default="native")
    parser.add_argument("--output", type=Path, help="new output folder on the desired drive")
    args = parser.parse_args()
    recovered = recover()
    print("Previous tests", recovered, flush=True)
    if args.suite == "recover":
        return int(bool(recovered["pending"]))
    out = (args.output or Path(os.environ.get("NEXT_QA_RESULTS", project/"runs")) /
           (args.suite+"-"+uuid.uuid4().hex)).absolute()
    print("Evidence",out,flush=True)
    if args.suite == "scale":
        sys.path.insert(0,str(project/"studio/scale"))
        from reproduce import reproduce
        out.mkdir(exist_ok=False,parents=True)
        with Run(out,suite="scale") as run:
            reproduce(run)
        return 0
    out.mkdir(exist_ok=False,parents=True)
    with Run(out,suite=args.suite) as run:
        env = dict(run.env(),NEXT_QA_RESULTS=str(out))
        def cargo(path, log, *extra):
            run.command(["cargo","test","--locked","--offline","--release",
                         "--target-dir",run.work/"target",*extra],log,env=env,cwd=path)
        if args.suite in {"native","core"}:
            cargo(project,"core.log")
        if args.suite in {"native","studio"}:
            cargo(project/"studio","studio.log")
            cargo(project/"studio","studio-offline.log","--no-default-features")
        if args.suite == "forge":
            cargo(project.parent/"next-forge","forge.log")
        if args.suite in {"native","offline"}:
            # Use the same source under test even if the distributed exe predates it.
            run.command(["cargo","build","--locked","--offline","--release",
                         "--target-dir",run.work/"target"],"build.log",env=env,cwd=project/"studio")
            run.command([sys.executable,project/"studio/qa/offline.py",
                         run.work/"target/release/next-studio.exe",out/"offline.json"],
                        "offline.log", env=env)
    return 0


if __name__ == "__main__":
    sys.exit(main())
