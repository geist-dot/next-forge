"""Managed offline check from sui: python -B next-forge/qa/team_lab.py

Supply --watch <dev_build.py output directory> --build <request ID> to reuse
that recorded pair of binaries. Omit both for a fresh isolated release build.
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

sys.dont_write_bytecode = True
from mission import Lab, key, require
from structure_lab import CODEX, ROOT, environment
from test_lifecycle import Run, digest, plain, recover, write_json


BINARIES = ("forge.exe", "next-forge.exe")


def stage_binaries(run, args, report):
    if args.watch is None:
        target = run.work / "t"
        run.command(["cargo", "build", "--offline", "--locked", "--release", "--bins",
                     "--target-dir", target], "build.log", cwd=ROOT, env=run.env(), timeout=1800)
        directory = target / "release"
        hashes = None
    else:
        folder = plain(args.watch)
        watch = json.loads(plain(folder / "watch.json").read_text(encoding="utf8"))
        require(Path(watch["output"]) == folder, "wrong watch directory")
        record = json.loads(plain(folder / (args.build + ".json")).read_text(encoding="utf8"))
        require(record["key"] == args.build and record["ok"] is True
                and record["action"] in ("build", "export"), "not a successful build")
        directory = plain(Path(record["binaries"]))
        expected = (folder / ("release-" + args.build) if record["action"] == "export"
                    else Path(watch["binaries"]))
        require(directory == expected, "binary directory does not match watcher")
        hashes = record["sha256"]
        require(set(hashes) == set(BINARIES), "wrong build contents")
        report["build"] = dict(watch=str(folder), id=args.build, action=record["action"])
    for name in BINARIES:
        destination = run.work / name
        shutil.copyfile(plain(directory / name), destination)
        actual = digest(destination)
        require(hashes is None or actual == hashes[name], "build mismatch: " + name)
        report["binaries"][name] = actual


def check_budget(t):
    b = t["budget"]
    regular, reviews = t["started"], t["reviews"]
    require(t["policyVersion"] == 2 and b["totalLimit"] == 8, "wrong team policy")
    require(regular == b["regularAssigned"] and reviews == b["reviewAssigned"],
            "ledger and roster disagree")
    require(t["roles"] <= t["maxRoles"] <= 6 and regular <= b["regularLimit"] <= 6
            and reviews + b["reviewReserve"] <= b["reviewLimit"]
            and regular + max(2, reviews + b["reviewReserve"]) <= b["totalLimit"],
            "review reserve spent on regular identities")
    require(t["usedTurns"] + b["lockedTurns"] + b["requiredTurns"] + b["availableTurns"]
            == t["teamTurns"], "turn budget mismatch")
    running = sum(m["status"] in ("running", "starting", "stopping") for m in t["members"])
    require(running <= 4, "more than four active roles")


def exercise(lab, cli, result):
    # Use the same engine with six available slots. Each mission must still
    # obey its own four-turn ceiling and the review reserve.
    cases = {
        "solo": (1, "", False),
        "new-builder": (1, "", True),
        "six": (6, "", True),
        "correct": (1, "[team:route] [team:inspect]", True),
        "signal-only": (1, "[team:request]", True),
    }
    pending = {}
    for name, (size, tag, review) in cases.items():
        fixes = 1 if size == 6 else 2
        if name == "solo":
            created = json.loads(cli("mission", "--json", "lab", "--structure", "team",
                                     "--start-roles", "1", "--solo", "--held", "--op", key()))
        else:
            created = lab.call("mission_new", mode="lab", op=key(), structure="team",
                               startRoles=size, prompt=tag + " 保留本轮检查记录，逐项复核。",
                               maxFixes=fixes, review=review, held=True)
        lab.id = pending[name] = created["id"]
        initial = lab.status()
        t = initial["team"]
        check_budget(t)
        reserve = 1 + fixes if review else 0
        require(t["budget"]["reviewReserve"] == reserve and initial["maxFixes"] == fixes
                and t["budget"]["regularLimit"] == 8 - max(2, reserve), "opening reserve")
        require(t["formalRoles"] == size and t["usedTurns"] == 0,
                "held roster is not the selected size")
        board = cli("mission", "status", lab.id, "--details")
        require(all(item in board for item in (f"{size} 人在岗", t["seats"], t["next"],
                "本档", f"预留 {reserve}", f"剩余修正 {fixes} 次", "锁定", "墙钟")),
                "team board omitted staffing, timing or budget")
        (lab.trace.parent / (name + "-before.txt")).write_text(board, encoding="utf8")
        started = lab.change("start", epoch=initial["epoch"])
        row = result[name] = dict(id=lab.id, samples=[])
        # This controller, never A's tool, buys the first independent audit.
        # Pin both versions from start rather than waiting for a worker request.
        if name in ("new-builder", "correct"):
            invite = lab.change("team-change", decision="invite", epoch=started["epoch"],
                                teamVersion=started["team"]["version"],
                                reason="实际控制者发现重复核验风险，请新人独立审计。")
            ticket = invite["team"]["obligation"]
            require(ticket["source"] == "controller" and invite["team"]["stage"] == "audit"
                    and invite["team"]["formalRoles"] == 1 and invite["team"]["roles"] == 2,
                    "manual invitation granted a role before audit")
            row["invite"] = dict(op=invite["op"], id=ticket["id"], work=ticket["work"])
        print("MISSION", name, lab.id, flush=True)
    while pending:
        for name, mid in list(pending.items()):
            lab.id = mid
            state = lab.status()
            t = state["team"]
            row = result[name]
            point = {k: t[k] for k in ("version", "stage", "seats", "formalRoles", "roles",
                                       "controller", "reviews", "usedTurns", "started", "budget", "obligation")}
            if not row["samples"] or row["samples"][-1] != point:
                row["samples"].append(point)
                print(name, state["phase"], point["stage"], point["seats"], flush=True)
                write_json(lab.trace.parent / (name + "-last.json"), state)
            check_budget(t)
            if name == "signal-only":
                require(t["started"] == 1 and t["obligation"] is None, "signal bought an audit")
            if t["stage"] == "correction" and name == "correct" and state["lead"]["status"] == "done":
                require(t["audit"]["outcome"] == "route" and "fix" not in row, "wrong finding")
                row["fix"] = lab.change("team-change", decision="correct", epoch=state["epoch"],
                                        teamVersion=t["version"],
                                        reason="停止重复记录，补齐前后核对再复核。")["op"]
            elif t["stage"] == "decision" and "invite" in row:
                correcting = name == "correct"
                require(t["audit"]["outcome"] == "clear" and ("fix" in row) == correcting
                        and t["audit"]["work"] == row["invite"]["work"]
                        and t["proposal"] == ["lead", "inspector" if correcting else "builder"],
                        "wrong audit or assignment")
                row["assign"] = lab.change("team-change", decision="assign", epoch=state["epoch"],
                                           teamVersion=t["version"],
                                           reason="核对审计与剩余工作后同意本次分工。")["op"]
            elif state["phase"] in ("delivered", "ready"):
                require(t["reviews"] == int(cases[name][2]), "review count")
                require(t["usedTurns"] <= t["teamTurns"], "budget exceeded")
                events = [e["event"] for e in state["history"]]
                if name in ("correct", "new-builder"):
                    require("assign" in row and events.count("team.invited") == 1
                            and "team.signal" not in events and events.count("team.first") == 1
                            and events.count("team.audit") == (2 if name == "correct" else 1)
                            and events.count("team.committed") == 1
                            and state["fixes"] == int(name == "correct")
                            and t["obligation"]["id"] == row["invite"]["id"]
                            and t["obligation"]["stage"] == "resolved", "missing onboarding")
                    steps = ["team.invited", "team.first", "team.audit"]
                    if name == "correct":
                        steps.extend(["team.corrected", "team.audit"])
                    steps.extend(["team.proposed", "team.receipt", "team.committed", "team.sealed"])
                    require([event for event in events if event in steps] == steps,
                            "duty started before audit, recheck or handoff")
                    receipts = [e["data"] for e in state["history"]
                                if e["event"] in ("team.first", "team.audit", "team.receipt")]
                    require({r["work"] for r in receipts} == {row["invite"]["work"]}
                            and len({r["thread"] for r in receipts}) == 1
                            and receipts[-1]["role"] == ("inspector" if name == "correct" else "builder"),
                            "wrong member took the assignment")
                if name == "signal-only":
                    require(events.count("team.signal") == 1 and "team.invited" not in events
                            and "team.first" not in events and "team.audit" not in events
                            and t["usedTurns"] == 2 and state["fixes"] == 0,
                            "a fact report must not allocate extra work")
                if name == "solo":
                    require(t["started"] == 1 and t["reviews"] == 0, "unexpected member")
                else:
                    require(state["phase"] == "delivered", "missing final review")
                    path = Path(state["candidate"]["path"]) / "project"
                    rev = state["lead"]["rev"]
                    require(f"核验 {rev}" in (path / f"checkpoint-{rev}.md").read_text(encoding="utf8"),
                            "missing integrated output")
                    if name == "correct":
                        require("核验 2" in (path / "checkpoint-2.md").read_text(encoding="utf8"),
                                "missing correction output")
                    if name in ("six", "new-builder"):
                        for seat in ("BCE" if name == "six" else "B"):
                            require((path / f"team-{seat}.md").is_file(), "missing contribution " + seat)
                row["final"] = state["phase"]
                del pending[name]
            else:
                require(t["stage"] not in ("blocked", "escalated") and state["phase"] in ("working", "reviewing"),
                        f"unexpected stop {name}: {t.get('reason')} {state.get('reason')}")
        if pending:
            time.sleep(min(.25, lab.remaining()))


def run_cases(run, result):
    env = dict(environment(run), NEXT_FORGE_PARALLEL="6")
    with (run.output / "host.log").open("wb") as log:
        opts = dict(cwd=run.work, env=env, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
        exe = run.work / "forge.exe"

        def cli(*args):
            return run.lease.run([exe, *args], **opts, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                 encoding="utf8", timeout=30, check=True).stdout

        info = json.loads(cli("info"))
        require(Path(info["home"]) == run.output / "home" and Path(info["codex"]) == CODEX
                and Path(info["local"]) == Path(env["CODEX_HOME"]), "wrong isolated runtime")
        engine = run.lease.popen([run.work / "next-forge.exe", "--engine"], **opts,
                                 stdin=subprocess.DEVNULL, stdout=log)
        try:
            lock = run.output / "home" / "engine.lock"
            until = time.monotonic() + 15
            while not lock.exists() or not lock.stat().st_size:
                require(engine.poll() is None and time.monotonic() < until, "engine did not start")
                time.sleep(.05)
            client = run.lease.popen([exe], **opts, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     encoding="utf8")
            try:
                lab = Lab(client, run.output)
                lab.deadline = time.monotonic() + 240
                exercise(lab, cli, result)
            finally:
                client.stdin.close()
                require(client.wait(timeout=12) == 0, "CLI failed")
        finally:
            require(engine.wait(timeout=120) == 0, "engine did not finish")
        for name in ("engine-error.txt", "mission-error.txt"):
            require(not (run.output / "home" / name).exists(), "unexpected error in " + name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--watch", type=Path)
    parser.add_argument("--build", help="dev_build.py build ID or warm")
    args = parser.parse_args()
    if (args.watch is None) != (args.build is None):
        parser.error("--watch and --build must be supplied together")
    if args.build is not None and not re.fullmatch(r"warm|[0-9]{19}-[0-9a-f]{12}", args.build):
        parser.error("invalid dev_build.py build ID")
    print("RECOVERY", recover(), flush=True)
    out = Path(os.environ.get("NEXT_QA_RESULTS", ROOT.parent / "work")).resolve() / ("tm-" + key()[:10])
    out.mkdir(parents=True, exist_ok=False)
    print("TEST", out, flush=True)
    with Run(out, suite="forge-team-lab") as run:
        report = dict(id=run.id, passed=False, binaries={})
        try:
            stage_binaries(run, args, report)
            run_cases(run, report)
            report["passed"] = True
        finally:
            write_json(out / "team.json", report)
    receipt = out / f"cleanup-{run.id}.json"
    if not receipt.is_file():
        print("RECOVERY", recover(only={run.id}), flush=True)
    cleanup = json.loads(plain(receipt).read_text(encoding="utf8"))
    require(cleanup["id"] == run.id and cleanup["cleanup"] == "done"
            and cleanup["outcome"] == "passed" and not cleanup["retained"], "incomplete cleanup")
    print("ALL PASS", receipt, flush=True)


if __name__ == "__main__":
    main()
