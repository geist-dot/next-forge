"""Managed Windows release build and repeat checks using a single temporary target.

From sui, start python -B next-forge/qa/dev_build.py --watch
Then use python -B next-forge/qa/dev_build.py --run <printed folder> test
Other requests are build, export and finish. Only export keeps release binaries.
The first build writes warm.json. Wait for the selected request's result JSON
before using its binaries. Stop with finish after any follow-up tests complete.
Each Cargo invocation times out at 30 minutes. Idle watchers close after 90.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT.parent / "next-native-isolated/qa"))
from test_lifecycle import Run, digest, plain, recover, write_json

REQUEST = re.compile(r"(\d{19}-[0-9a-f]{12})\.(build|test|export|finish)")
NAMES = ("forge.exe", "next-forge.exe")


def execute(run, key, action):
    target = run.work / "t"
    env = dict(run.env(), CARGO_TARGET_DIR=str(target), NEXT_QA_RESULTS=str(run.output))
    record = dict(action=action, key=key, logs=[], ok=True)
    commands = [("forge", ROOT, "test"), ("observer", ROOT/"observer", "test")] if action == "test" else [
        ("build", ROOT, "build")]
    for label, folder, operation in commands:
        log = f"{key}-{label}.log"
        args = ["cargo", operation, "--release", "--locked", "--offline", "--target-dir", target]
        if operation == "build":
            args.extend(["--bin", "forge", "--bin", "next-forge"])
        record["logs"].append(log)
        try:
            run.command(args, log, cwd=folder, env=env, timeout=1800)
        except (subprocess.SubprocessError, OSError) as error:
            record.update(ok=False)
            record.setdefault("errors", []).append(str(error))
    if record["ok"] and action != "test":
        directory = target / "release"
        try:
            hashes = {name: digest(directory/name) for name in NAMES}
            if action == "export":
                destination = run.output / ("release-" + key)
                destination.mkdir()
                for name in NAMES:
                    shutil.copyfile(directory/name, destination/name)
                    if digest(destination/name) != hashes[name]:
                        raise OSError("export mismatch " + name)
                directory = destination
            record.update(binaries=str(directory), sha256=hashes)
        except OSError as error:
            record.update(ok=False, errors=[str(error)])
    write_json(run.output / (key + ".json"), record)
    print(json.dumps(record), flush=True)
    return record["ok"]


def watch():
    print("Previous tests", recover(), flush=True)
    base = Path(os.environ.get("NEXT_QA_RESULTS", ROOT/"qa-results")).resolve()
    out = base / ("d-" + uuid.uuid4().hex[:10])
    out.mkdir(parents=True)
    finish = None
    run = Run(out, suite="forge-dev")
    try:
        with run:
            info = dict(pid=os.getpid(), run=run.id, output=str(out), binaries=str(run.work/"t/release"))
            (out/"requests").mkdir()
            write_json(out/"watch.json", info)
            print(json.dumps(info), flush=True)
            results = {"build": execute(run, "warm", "build")}
            deadline = time.monotonic() + 5400
            while time.monotonic() < deadline:
                signals = sorted(f for f in (out/"requests").iterdir() if REQUEST.fullmatch(f.name))
                if not signals:
                    time.sleep(.4)
                    continue
                request = signals[0]
                key, action = REQUEST.fullmatch(request.name).groups()
                request.rename(out / (request.name + ".accepted"))
                if action == "finish":
                    finish = key
                    break
                results["build" if action == "export" else action] = execute(run, key, action)
                deadline = time.monotonic() + 5400
            if not finish:
                raise TimeoutError("watch idle for 90 minutes")
            if not all(results.values()):
                raise RuntimeError(f"latest checks failed: {results}")
    finally:
        receipt = out / f"cleanup-{run.id}.json"
        state = json.loads(receipt.read_text(encoding="utf8")) if receipt.exists() else {}
        result = dict(action="finish", ok=state.get("outcome") == "passed" and state.get("cleanup") == "done",
                      receipt=str(receipt), cleanup=state.get("cleanup","pending"))
        write_json(out/"closed.json", result)
        if finish:
            write_json(out/(finish+".json"), result)
        print(json.dumps(result), flush=True)
    return int(not result["ok"])


def submit(folder, action, wait):
    out = plain(folder.resolve(strict=True))
    info = json.loads(plain(out/"watch.json").read_text(encoding="utf8"))
    if info["output"] != str(out) or (out/"closed.json").exists():
        raise ValueError("wrong folder or closed watcher")
    key = f"{time.time_ns():019d}-{uuid.uuid4().hex[:12]}"
    response = out/(key+".json")
    (plain(out/"requests") / (key+"."+action)).touch(exist_ok=False)
    print("Result", response, flush=True)
    if not wait:
        return 0
    limit = time.monotonic()+wait
    while time.monotonic() < limit:
        if response.exists():
            answer = json.loads(response.read_text(encoding="utf8"))
            print(json.dumps(answer))
            return int(not answer["ok"])
        if action != "finish" and (out/"closed.json").exists():
            raise RuntimeError("watch closed before processing request")
        time.sleep(.4)
    raise TimeoutError("wait expired, request may still complete")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--watch", action="store_true")
    mode.add_argument("--run", type=Path)
    parser.add_argument("action", choices=["build","test","export","finish"], nargs="?")
    parser.add_argument("--wait", default=3700, type=int, help="response timeout in seconds, 0 for asynchronous")
    args = parser.parse_args()
    if bool(args.run) != bool(args.action) or not 0 <= args.wait <= 7200:
        parser.error("--run requires an action, --wait must be between 0 and 7200")
    return watch() if args.watch else submit(args.run, args.action, args.wait)


if __name__ == "__main__":
    sys.exit(main())
