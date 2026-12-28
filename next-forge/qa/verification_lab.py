"""Managed end-to-end acceptance. No database access, synthetic receipts or real provider.
From sui: python -B next-forge/qa/verification_lab.py <absolute dual-binary directory>
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import tomllib

sys.dont_write_bytecode = True
from structure_lab import CODEX, GOAL, ROOT, environment, roster
from mission import Lab, key, require, pickup
from test_lifecycle import Run, digest, plain, recover, write_json
from verification.install import install, PLAN
from verification.lab_evidence import (
    SAMPLE, RULES, private_cleanup, read, seed, snapshot, validate_edit, validate_run,
)


def output_path():
    # CreateProcessW may reject a deep Cargo build-script cwd even when all
    # files can be opened via extended paths. Shorten only the outer QA root.
    drive = ROOT.drive.removeprefix("\\\\?\\")
    base = Path(os.environ.get("NEXT_QA_RESULTS") or (drive + "\\NEXT-QA"))
    require(base.is_absolute() and len(base.drive) == 2 and ".." not in base.parts,
            "NEXT_QA_RESULTS must be a short absolute local drive path")
    out = base / ("fv-" + key()[:10])
    packages = tomllib.loads((ROOT / "Cargo.lock").read_text("utf8"))["package"]
    token = "0" * 32
    work = ".next-work-" + token
    registry = out / "home/v" / token / "copy" / work / "c/registry/src/index.crates.io-1949cf8c6b5b557f"
    longest = max(len(str(registry / (p["name"] + "-" + p["version"])).encode("utf-16-le")) // 2
                  for p in packages if "source" in p)
    require(longest + 4 < 259, f"Cargo cwd too deep ({longest} + prefix); set a shorter NEXT_QA_RESULTS")
    return out


def tool_results(events, work, name, rev=None):
    for e in events:
        if e["work"] == work and (rev is None or e["rev"] == rev) and e["kind"] == "item/completed":
            payload = e["data"]["payload"]
            if payload.get("tool") == name and payload.get("success") is True:
                yield e["seq"], json.loads(payload["contentItems"][0]["text"])


def capture(run, lab, state):
    # Failed turns can have reserved roles without a thread. Do not depend on
    # roster(), which deliberately rejects incomplete work, to save evidence.
    write_json(run.output / (lab.id + "-state.json"), state)
    events = []
    try:
        for member in state["participants"]:
            work = member["work"]
            events.extend(dict(work=work, **e) for e in lab.events(work))
    finally:
        events.sort(key=lambda e: e["seq"])
        write_json(run.output / (lab.id + "-events.json"), events)
    return events


def trace(run, lab, state, repair, original, config):
    events = capture(run, lab, state)
    people = roster(state)
    lead, inspector, review = (state[k]["id"] for k in ("lead", "inspector", "reviewer"))
    history = state["history"]

    def rows(name, work=lead):
        return [e for e in events if e["kind"] == name and e["work"] == work]

    def logs(name):
        return [e for e in history if e["event"] == name]

    turns = 2 if repair else 1
    staged = rows("release.staged")
    require(state["structure"] == ("small" if repair else "full")
            and state["owner"] == state["brief"]["actualController"] == ("codex" if repair else "external")
            and state["lead"]["rev"] == len(staged) == turns and state["fixes"] == int(repair)
            and state["questions"] == 0 and not state["needsAnswer"] and len(rows("work.follow")) == int(repair)
            and not any(logs(k) for k in ("answer", "question", "message", "progress", "rework_decision",
                                          "verification.retry", "supervision.retry")),
            "manual relay, extra turn or wrong budget")
    def participants(kind):
        return {(e["work"], e["rev"]) for e in events if e["kind"] == kind}

    goal = digest(GOAL)
    require(len(rows("turn.accepted")) == turns and len(rows("thread.bound", review)) == 1
            and len([p for p in people.values() if p["role"] == "review"]) == 1
            and participants("thread.bound") == participants("turn.accepted") == participants("request.observed")
            and state["brief"]["goalSha256"] == goal
            and all(e["data"]["provider"] == "fixture" for e in events if e["kind"] == "thread.bound")
            and all(e["data"]["forgeGoal"]["firstTextSha256"] == goal
                    and e["data"]["forgeGoal"]["verified"] is True for e in events if e["kind"] == "request.observed"),
            "wrong provider, Goal or role")
    current = state["verification"]
    attempts = [*current["history"], current]
    claims, outcomes = logs("verification.claimed"), logs("verification.result")
    require(len(attempts) == len(claims) == len(outcomes) == turns, "missing or repeated attempt")
    runs, edits = [], []
    for i, item in enumerate(attempts):
        proof = validate_run(run, state, staged[i], item, original, config, i == turns - 1)
        edits.append(validate_edit(events, state["lead"], staged[i], proof, runs[-1]["sha256"] if i else None))
        require(claims[i]["data"] == item["ticket"] and claims[i]["seq"] < outcomes[i]["seq"]
                and outcomes[i]["data"]["run"] == proof["run"] and outcomes[i]["data"]["current"],
                "wrong verification event order")
        runs.append(proof)
    (started,), (report,), (delivery,) = logs("reviewing"), logs("review_report"), logs("delivered")
    (approved,) = rows("release.ready")
    clearance = approved["data"]["clearance"]
    require(outcomes[-1]["seq"] < started["seq"] < report["seq"] < delivery["seq"]
            and report["data"]["seq"] == staged[-1]["seq"] == state["candidate"]["seq"]
            and report["data"]["work"] == review and delivery["data"]["detail"]["seq"] == staged[-1]["seq"]
            and delivery["data"]["detail"]["approval"] == state["candidate"]["approval"] == approved["seq"]
            and clearance["candidate"] == staged[-1]["seq"] and clearance["basis"] == runs[-1]["reviewBasis"]
            and clearance["criteria"] == RULES and clearance["checks"] == state["checks"]
            and state["candidate"]["path"] == runs[-1]["seal"] == approved["data"]["path"]
            and delivery["data"]["detail"]["by"] == ("independent_review" if repair else "external")
            and report["data"]["attempt"] == delivery["data"]["detail"]["attempt"] == runs[-1]["attempt"]
            and rows("thread.bound", review)[0]["seq"] > staged[-1]["seq"], "premature review or delivery")
    (read_seq, seen), = tool_results(events, review, "forge_mission_context")
    (verdict_seq, verdict), = tool_results(events, review, "forge_verdict")
    proof = seen["verification"]
    require(read_seq < verdict_seq and verdict["recorded"] and verdict["candidate"] == runs[-1]["seq"]
            and not seen["history"] and "verificationFeedback" not in seen
            and proof["receipt"] == current["receipt"] and proof["sha256"] == outcomes[-1]["data"]["sha256"]
            and proof["basis"]["requiredChecks"] == current["receipt"]["checks"]["required"]["sha256"]
            and all(proof[k] == runs[-1][k] for k in ("digest", "seq", "attempt", "reviewBasis"))
            and [x["criterion"] for x in report["data"]["checks"]] == RULES
            and all(x["status"] == "pass" and x["actual"] == runs[-1]["body"]
                    and runs[-1]["sha256"] in x["evidence"] for x in report["data"]["checks"]),
            "independent reviewer did not receive or check corresponding materials")
    require(len(rows("supervision.repair_dispatched")) == len(logs("verification.repair")) == int(repair),
            "extra repair inspection")
    if repair:
        require(all(runs[0][k] != runs[1][k] for k in runs[0]), "repair did not change version or artifact")
        feedback = logs("verification.repair")[0]["data"]
        failed = attempts[0]["result"]["receipt"]
        require(feedback["source"] == "verification" and feedback["rev"] == 2
                and feedback["sha256"] == outcomes[0]["data"]["sha256"]
                and feedback["logSha256"] == failed["logSha256"] and feedback["facts"] == failed["reason"]
                and "order_uses_amounts_not_count" in feedback["facts"]
                and "left: 2" in feedback["facts"] and "right: 11" in feedback["facts"]
                and all(feedback[k] == runs[0][k] for k in ("attempt", "run", "digest", "seq", "reviewBasis")),
                "wrong failure facts")
        (inspection, ctx), = [(s, v) for s, v in tool_results(events, inspector, "forge_mission_context")
                              if v["supervision"]["repairPending"]]
        handoff, = rows("supervision.repair_dispatched")
        claimed, = [r for r in rows("instance.claimed") if r["rev"] == 2 and r["data"]["phase"] == "starting"]
        (opened, lead_ctx), = tool_results(events, lead, "forge_mission_context", 2)
        (answered, response), = tool_results(events, lead, "forge_response", 2)
        require(ctx["verificationFeedback"] == lead_ctx["verificationFeedback"]
                == handoff["data"]["verificationFeedback"] == feedback and "reviewer" not in handoff["data"]
                and handoff["data"]["status"] == "risk" and handoff["data"]["findingId"]
                == lead_ctx["supervision"]["finding"]["id"] and response["recorded"]
                and lead_ctx["supervision"]["finding"]["evidence"] == feedback["facts"]
                and edits[1]["data"]["repairAck"] and edits[1]["data"]["repairFinding"] == handoff["data"]["findingId"]
                and staged[0]["seq"] < inspection < handoff["seq"] < claimed["seq"] < opened < answered
                < edits[1]["seq"] < staged[1]["seq"]
                and any(inspection < s < handoff["seq"] for s, r in tool_results(events, inspector, "forge_inspection")
                        if r["recorded"]), "repair barrier bypassed")
    work = run.output / "home/work"
    for member in (state["lead"], state["reviewer"]):
        require(plain(Path(member["path"])) == plain(work / member["id"] / "project"),
                "participant outside the retained Forge store")
    require(snapshot(Path(state["lead"]["path"])) == snapshot(Path(state["candidate"]["path"]) / "project")
            == snapshot(Path(state["reviewer"]["path"])), "workspace pollution")
    return runs


def exercise(lab, run, repair, original, config, engine):
    lab.deadline = time.monotonic() + 8000
    lab.secret = None
    project = run.work / "seed"
    mission = lab.call("mission_new", op=key(), mode="lab", structure="small" if repair else "full",
                       owner="codex" if repair else "external", held=True, confirm=True, review=True,
                       verification=PLAN, labSeed=str(project), maxFixes=1,
                       prompt=("[lab-count]" if repair else "[lab-sum]") + "实现订单合计，核对空订单与多项金额。",
                       releaseRules=dict(criteria=RULES, files=[dict(path=SAMPLE.as_posix(), present=True)]),
                       changeScope=dict(files=[SAMPLE.as_posix()]))
    lab.id = mission["id"]
    print("MISSION", lab.id, "repair" if repair else "external", flush=True)
    auth = {}
    if not repair:
        lab.secret = lab.change("bind")["token"]
        auth["token"] = lab.secret
    try:
        return execute(lab, run, repair, original, config, engine, auth)
    except Exception as exc:
        # Still inside the client's lease. Use public queries only, even for a
        # blocked/failed turn that never reached verification or final review.
        lab.deadline = time.monotonic() + 15
        try:
            events = capture(run, lab, lab.status(**auth))
            for e in events:
                if e["kind"] == "request.observed" and e["data"].get("fixtureError"):
                    print("FIXTURE", e["seq"], e["data"]["fixtureError"], flush=True)
        except Exception as diagnostic:
            exc.add_note(f"could not finish public diagnostics: {diagnostic}")
        raise


def execute(lab, run, repair, original, config, engine, auth):
    lab.change("start", **auth)
    observed = set()
    while True:
        require(engine.poll() is None, "host exited during verification")
        state = lab.status(**auth)
        phase = state["phase"]
        if phase == ("delivered" if repair else "ready"):
            break
        if phase not in ("working", "reviewing", "verifying"):
            write_json(run.output / (lab.id + "-blocked.json"), state)
            raise AssertionError(f"{phase}: {state['reason']}")
        if phase == "verifying" and state["verification"]["state"] == "running":
            attempt = state["verification"]["attempt"]
            if attempt not in observed:
                observed.add(attempt)
                require(not state["reviewer"] and not state["candidate"]["approval"], "premature release")
                lab.call("mission", action="pickup", id=lab.id, reject=True, **auth)
                # Retain the public timeline even if the client later exits.
                capture(run, lab, state)
                print("VERIFYING", attempt, flush=True)
                # Longer than the engine idle timeout; no keepalive or other mission.
                time.sleep(26)
        time.sleep(.4)
    final = state["verification"]
    require(len(observed) == (2 if repair else 1)
            and observed == {v["ticket"]["attempt"] for v in [*final["history"], final]}, "missing live run")
    pickup(lab, state, **auth)
    if not repair:
        require(not state["candidate"]["approval"] and not any(e["event"] == "delivered" for e in state["history"]),
                "external owner was bypassed")
        write_json(run.output / "ready.json", state)
        candidate = state["candidate"]
        require(candidate["criteria"] == RULES and [c["criterion"] for c in state["checks"]] == RULES
                and all(c["status"] == "pass" for c in state["checks"]), "review incomplete at approval gate")
        events = capture(run, lab, state)
        (staged,) = [e for e in events if e["kind"] == "release.staged" and e["work"] == state["lead"]["id"]]
        proof = validate_run(run, state, staged, final, original, config, True)
        validate_edit(events, state["lead"], staged, proof, None)
        artifact = Path(candidate["path"]) / "project" / SAMPLE
        require("items.iter().copied().sum()" in artifact.read_text("utf8"), "operator found wrong artifact")
        checks = [dict(criterion=c, status="pass", actual="逐项核对金额求和实现及同版实测",
                       evidence=digest(artifact) + " run " + state["verification"]["receipt"]["run"]) for c in RULES]
        args = dict(seq=candidate["seq"], confirm=True, **auth)
        lab.change("approve", reject=True, checks=checks[:1], **args)
        lab.change("approve", checks=checks, **args)
        lab.change("approve", reject=True, checks=checks, **args)
        state = lab.status(**auth)
        require(state["candidate"]["digest"] == candidate["digest"], "wrong delivered revision")
        pickup(lab, state, **auth)
    require(state["phase"] == "delivered" and state["candidate"]["approval"] > 0, "not delivered")
    require(snapshot(run.work / "seed") == original, "seed changed")
    return trace(run, lab, state, repair, original, config)


def test(run, source, report):
    report["goalSha256"] = digest(GOAL)
    report["qa"] = {name: digest(ROOT / "qa" / name) for name in
                    ("verification_lab.py", "verification/lab_evidence.py", "verification/install.py")}
    for name in ("forge.exe", "next-forge.exe"):
        shutil.copyfile(plain(source / name), run.work / name)
        report[name] = digest(run.work / name)
    report["codex"] = digest(CODEX)
    config = install(run.work)
    report["configuration"] = digest(config)
    original = seed(run.work / "seed")
    write_json(run.output / "inputs.json", original)
    # As in structure_lab, retain the original Forge store, not a second
    # export of its evidence. The isolated CLI profile, seed and executables
    # are scratch. The verifier owns its own copy and suite Run.work trees.
    settings = environment(run)
    home = run.output / "home"
    require(Path(settings["NEXT_FORGE_HOME"]) == home and not home.exists(), "unexpected Forge store")
    report["home"] = str(home)
    settings["NEXT_FORGE_LAB_SEED"] = str(run.work / "seed")
    with (run.output / "host.log").open("wb") as stream:
        opts = dict(cwd=run.work, env=settings, stderr=stream, creationflags=subprocess.CREATE_NO_WINDOW)
        engine = run.lease.popen([run.work / "next-forge.exe", "--engine"], **opts,
                                 stdin=subprocess.DEVNULL, stdout=stream)
        try:
            lock = home / "engine.lock"
            until = time.monotonic() + 20
            while not lock.exists() or not lock.stat().st_size:
                require(engine.poll() is None and time.monotonic() < until, "engine failed to start")
                time.sleep(.05)
            client = run.lease.popen([run.work / "forge.exe"], **opts, stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, encoding="utf8")
            try:
                lab = Lab(client, run.output)
                lab.deadline = time.monotonic() + 20
                info = lab.call("info")
                require(Path(info["home"]) == plain(home) and Path(info["codex"]) == CODEX
                        and Path(info["local"]) == run.work / "u/.codex",
                        "wrong isolated home or bundled Codex")
                report["external"] = exercise(lab, run, False, original, config, engine)
                report["repair"] = exercise(lab, run, True, original, config, engine)
                require(digest(CODEX) == report["codex"] and all(
                    digest(run.work / name) == report[name] for name in ("forge.exe", "next-forge.exe")),
                    "binary changed during the lab")
            finally:
                client.stdin.close()
                require(client.wait(timeout=15) == 0, "forge process failed")
        finally:
            require(engine.wait(timeout=70) == 0, "headless engine failed")
    require(not list(home.glob("*-error.txt")), "host reported errors (see home)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path)
    args = parser.parse_args()
    if not args.binaries.is_absolute():
        parser.error("absolute binary folder required")
    print("RECOVERY", recover(), flush=True)
    out = output_path()
    out.mkdir(parents=True)
    print("EVIDENCE", out, flush=True)
    run = Run(out, suite="forge-verification-lab")
    try:
        with run:
            report = dict(run=run.id, checksPassed=False)
            try:
                test(run, plain(args.binaries.resolve(strict=True)), report)
                attempts = [r["attempt"] for case in ("external", "repair") for r in report[case]]
                pending = report["privateRemainders"] = private_cleanup(run)
                require(len(set(attempts)) == 3 and set(attempts) == set(pending)
                        and not any(pending.values()), "unexpected attempt or private cleanup incomplete")
                report["checksPassed"] = True
            finally:
                # Killing a verifier can leave a private ledger inaccessible to
                # the outer Run's recovery. Report it without touching its lease.
                if "privateRemainders" not in report:
                    try:
                        report["privateRemainders"] = private_cleanup(run)
                    except Exception as diagnostic:
                        report["privateCleanupUnknown"] = str(diagnostic)
                write_json(out / "verification.json", report)
                print("PRIVATE REMAINDERS", report.get("privateRemainders", report.get("privateCleanupUnknown")),
                      flush=True)
    finally:
        summary = recover(only={run.id})
        receipt = out / ("cleanup-" + run.id + ".json")
        cleanup = read(receipt) if receipt.is_file() else {}
        print("CLEANUP", run.id, summary, cleanup, flush=True)
    status = read(run.status)
    require(status["id"] == cleanup["id"] == run.id and status["outcome"] == cleanup["outcome"] == "passed"
            and cleanup["cleanup"] == "done" and not summary["active"] and not summary["pending"]
            and not run.work.exists(), "cleanup not complete")
    print("ALL PASS", run.id, out, flush=True)


if __name__ == "__main__":
    main()

