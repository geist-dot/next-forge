"""Managed offline check of startup loading and refresh across two Forge clients.

From sui: python -B next-forge/qa/profile_cache.py <folder containing forge.exe>
"""
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import time

from profile_round import CATALOG, TASK
from structure_lab import environment, GOAL
from mission import Lab, ROOT, key, require
from test_lifecycle import Run, digest, recover, write_json


@contextmanager
def client(run, env, name):
    with (run.output / f"{name}.log").open("wb") as log:
        proc = run.lease.popen([run.work / "forge.exe"], cwd=run.work, env=env,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log,
                               encoding="utf8", creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            lab = Lab(proc, run.output)
            lab.deadline = time.monotonic() + 45
            lab.call("info")  # Startup barrier, without asking for the catalogue.
            yield lab
        finally:
            proc.stdin.close()
            require(proc.wait(timeout=10) == 0, name + " failed")


def held(lab, structure):
    # Allocate the real set of roles without starting any model or engine.
    request = dict(mode="lab", op=key(), prompt=TASK, structure=structure, held=True)
    mission = lab.call("mission_new", **request)
    require(mission["phase"] == "held", "unexpected engine start")
    return request, mission


def check_goal(lab, pair, source, expected):
    request, mission = pair
    require(lab.call("mission_new", **request) == mission, "replay changed mission")
    state = lab.call("mission", action="status", id=mission["id"])
    brief = state["brief"]
    require(brief["goalSource"] == source and brief["goalSha256"] == expected, "unexpected Goal")
    roles = state["participants"]
    require(len(roles) == (3 if request["structure"] == "small" else 4), "missing role")
    for role in roles:
        work = lab.call("get", id=role["work"])
        require(work["forgeGoalSha256"] == expected and not work["thread"], "wrong version or running")
    return dict(source=source, sha256=expected, roles=len(roles))


def exercise(run, source, report):
    exe = run.work / "forge.exe"
    shutil.copyfile(source / exe.name, exe)
    report["forge"] = digest(exe)
    env = environment(run)
    env.update(PROMPT_HELPER_DATA_ROOT=str(run.work), NEXT_FORGE_HOME=str(run.work / "home"),
               NEXT_FORGE_CODEX=str(run.work / "no-codex.exe"))
    file = run.work / "profiles.json"
    shutil.copyfile(CATALOG, file)
    report["source"] = digest(file)
    data = json.loads(file.read_text(encoding="utf-8-sig"))
    rows = data["profiles"]
    changed = next(i for i, p in enumerate(rows) if p["developer"]["mode"] == "replace")
    with client(run, env, "writer") as writer, client(run, env, "reader") as reader:
        file.rename(run.work / "original.json")
        old = writer.call("profiles")
        require([(p["id"], p["name"]) for p in old] == [(p["id"], p["name"]) for p in rows]
                and reader.call("profiles") == old, "startup did not load the entire library")
        report["preloaded"] = len(old)
        writer.call("profiles", refresh=True, reject=True)
        require(writer.call("profiles") == old, "missing file discarded the previous catalogue")

        # A valid change plus an invalid layer in another entry must fail as one unit.
        rows[changed]["developer"]["text"] += "\nOFFLINE-" + key()
        other = rows[(changed + 1) % len(rows)]["base"]
        mode = other["mode"]
        other["mode"] = "invalid"
        write_json(file, data)
        writer.call("profiles", refresh=True, reject=True)
        require(writer.call("profiles") == reader.call("profiles") == old, "partial update leaked")
        report["retainedOnFailure"] = ["missing", "invalid layer"]

        other["mode"] = mode
        write_json(file, data)
        require(writer.call("profiles") == old, "valid edits applied without refresh")
        fresh = writer.call("profiles", refresh=True)
        require(len(fresh) == len(old) and fresh[changed]["id"] == old[changed]["id"]
                and fresh[changed]["digest"] != old[changed]["digest"]
                and all(a == b for i, (a, b) in enumerate(zip(old, fresh)) if i != changed),
                "expected exactly one changed digest")
        file.rename(run.work / "updated.json")
        require(reader.call("profiles") == writer.call("profiles") == fresh,
                "peer could not see refreshed catalogue without source")
        report.update(before=old[changed], after=fresh[changed], peerUpdated=True)
        reader.call("new", reject=True, mode="lab", op=key(), prompt=TASK,
                    profileId=old[changed]["id"], profileDigest=old[changed]["digest"])
        error = json.loads(reader.trace.read_text(encoding="utf8").splitlines()[-1])["error"]
        require("方案" in error and any(s in error for s in ("更新", "变化", "版本")),
                "unexpected reason for rejection: " + error)
        report["staleRejected"] = error
        initial = held(reader, "small")
        base = dict(mode="replace", text="OFFLINE-" + key())
        rows.append(dict(id="forge-goal", name="Goal", base=base, developer=dict(mode="native")))
        write_json(file, data)
        require(writer.call("profiles", refresh=True) == fresh, "mission base in ordinary profiles")
        updated = held(reader, "full")
        wanted = hashlib.sha256(base["text"].encode()).hexdigest()
        base["text"] = "  "
        write_json(file, data)
        writer.call("profiles", refresh=True, reject=True)
        check_goal(writer, held(writer, "small"), "forge-goal", wanted)
        rows.pop()
        write_json(file, data)
        writer.call("profiles", refresh=True)
        report["goals"] = [
            check_goal(reader, initial, "embedded", digest(GOAL)),
            check_goal(reader, updated, "forge-goal", wanted),
            check_goal(reader, held(reader, "small"), "embedded", digest(GOAL)),
        ]
        file.rename(run.work / "removed.json")
        with client(run, env, "cold") as cold:
            cold.call("profiles", reject=True)
            check_goal(cold, held(cold, "full"), "embedded", digest(GOAL))
            check_goal(cold, updated, "forge-goal", wanted)
            report["coldFallback"] = True


def main():
    source = Path(sys.argv[1]).resolve(strict=True)
    print("RECOVERY", recover(), flush=True)
    out = ROOT.parent / "work" / ("fc-" + key()[:10])
    out.mkdir()
    print("EVIDENCE", out, flush=True)
    with Run(out, suite="forge-profile-cache") as run:
        report = dict(run=run.id, passed=False)
        try:
            exercise(run, source, report)
            report["passed"] = True
        finally:
            write_json(out / "cache.json", report)
    receipt = out / f"cleanup-{run.id}.json"
    require(receipt.is_file(), "cleanup pending: " + run.id)
    state = json.loads(receipt.read_text(encoding="utf8"))
    require(state["cleanup"] == "done" and state["outcome"] == "passed", "pending cleanup")
    print("PASS", receipt, flush=True)


if __name__ == "__main__":
    main()
