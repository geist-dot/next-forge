"""Managed local lab only. Crash the dedicated process handle we start, never another engine."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from mission import ROOT, Lab, identity, key, require, sequence
from test_files import stage, launch
from test_lifecycle import write_json


def private_engine(folder, env):
    engine = launch(folder, [folder/"next-forge.exe", "--engine"], cwd=folder, env=env,
                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    creationflags=subprocess.CREATE_NO_WINDOW)
    lock = folder/"home/engine.lock"
    until = time.monotonic() + 12
    while time.monotonic() < until:
        require(engine.poll() is None, "test engine failed to start")
        try:
            lock.read_bytes()
        except FileNotFoundError:
            pass
        except PermissionError:
            return engine
        time.sleep(.05)
    engine.terminate()
    engine.wait(timeout=8)
    raise TimeoutError("test engine did not acquire its private lock")


def crash(lab, engine):
    created = lab.create("external", peer=False, review=False, held=True, fixes=1)
    lead = created["lead"]["id"]
    token = lab.change("bind")["token"]
    lab.secret = token
    params = dict(token=token, op=key(), epoch=lab.status()["epoch"])
    accepted = lab.change("start", **params)
    require(lab.change("start", **params) == accepted, "duplicated dispatch receipt")
    patch = None
    while lab.remaining():
        current = lab.status()["lead"]
        if current["status"] == "running":
            path = Path(current["path"])/"checkpoint-1.md"
            if path.exists():
                patch = path
                break
        require(current["status"] not in ("failed","unknown","done"), "no crash point")
        time.sleep(.04)
    require(engine.poll() is None, "lost owned engine")
    engine.kill()
    engine.wait(timeout=8)
    lab.log("test_host_crashed", pid=engine.pid, lead=lead, patch=patch.is_file())
    return lead, patch, params, accepted


def recover_unknown(lab, crash_data):
    lead, patch, params, accepted = crash_data
    blocked = lab.wait("blocked")
    require(blocked["lead"]["status"] == "unknown" and patch.is_file(), "recovery lost unknown status or file")
    require(lab.change("start", **params) == accepted, "lost original start receipt")
    lab.change("rework", text="不得自动重派未知轮次", reject=True)
    events = lab.events(lead)
    require(sum(e["kind"] == "turn.dispatch" for e in events) == 1, "unknown turn dispatched twice")
    require(any(e["kind"] == "files.measured" and e["data"]["afterRecovery"]
                and e["data"]["changed"] == 1 for e in events), "no recovered file inventory")
    lab.change("revoke")
    lab.change("start", reject=True, **params)
    lab.change("resume")
    check = lab.wait("blocked")
    require(check["lead"]["status"] == "unknown" and check["owner"] == "codex", "unknown state changed")
    lab.call("resolve", id=lead, rev=1, op=key(), confirmed=False, reason="未核实", reject=True)
    lab.call("resolve", id=lead, rev=2, op=key(), confirmed=True, reason="轮次不符", reject=True)
    require(lab.status()["lead"]["status"] == "unknown", "invalid confirmation changed unknown result")
    require("桌面演示" in patch.read_text(encoding="utf8"), "interrupted file is not the lab checkpoint")
    args = dict(id=lead, rev=1, op=key(), confirmed=True,
                reason="已核对演练本地 checkpoint-1.md 及恢复测量，旧引擎已停止")
    require(lab.call("resolve", **args) == lab.call("resolve", **args), "resolve receipt not stable")
    stopped = lab.status()
    require(stopped["lead"]["status"] == "stopped" and stopped["fixes"] == 0,
            "manual resolution restarted the work or spent repair budget")
    time.sleep(.7)
    rows = lab.events(lead)
    require(sum(e["kind"] == "turn.dispatch" for e in rows) == 1, "resolved turn restarted without rework")
    require(sum(e["kind"] == "work.checked" for e in rows) == 1, "duplicate manual resolution")
    repair = dict(op=key(), text="仅补做第二轮核验", epoch=stopped["epoch"])
    require(lab.change("rework", **repair) == lab.change("rework", **repair), "duplicate repair receipt")
    ready = lab.wait("ready")
    require(ready["lead"]["rev"] == 2 and ready["fixes"] == ready["maxFixes"] == 1,
            "wrong revision or budget after recovery")
    lab.change("rework", text="拒绝预算之外的第三轮", reject=True)
    final = lab.status()
    require(final["phase"] == "ready" and identity(final) == identity(ready), "budget override changed candidate")
    rows = lab.events(lead)
    dispatches = [e["rev"] for e in rows if e["kind"] == "turn.dispatch"]
    require(dispatches == [1,2], "expected one dispatch per round")
    require(sequence(rows,"work.checked",1) < sequence(rows,"work.follow",2) < sequence(rows,"turn.dispatch",2),
            "repair dispatched before resolution")
    lab.log("crash_recovery", mission=lab.id, survived=True, dispatches=dispatches, fixes=final["fixes"])
    print("PASS crash, manual confirmation, explicit repair and hard limit", flush=True)
    return dict(mission=lab.id, fileSurvived=True, dispatches=dispatches, resolved=True, fixes=final["fixes"])


def replacement(lab):
    lab.create("external", peer=True, review=False, held=True, fixes=1)
    old = lab.change("bind")["token"]
    lab.secret = old
    op = dict(token=old, op=key(), epoch=lab.status()["epoch"], text="固定的普通消息")
    require(lab.change("post", **op) == lab.change("post", **op), "post deduplication")
    require(sum(e["event"] == "message" for e in lab.status()["history"]) == 1, "duplicate event")
    token = lab.change("bind")["token"]
    require(token != old, "no token rotation")
    lab.secret = token
    lab.change("post", reject=True, **op)
    lab.change("start", token=old, reject=True)
    lab.change("submit", name="criteria.md", text="原样例 A", token=token)
    lab.change("start", token=token)
    ready = lab.wait("ready")
    orig = identity(ready)
    old_version = ready["submission"]["version"]
    args = dict(name="criteria.md", text="指定替换为样例 B", token=token)
    lab.change("submit", reject=True, **args)
    lab.change("pause", token=token)
    amendment = dict(**args, op=key(), epoch=lab.status()["epoch"])
    require(lab.change("submit", **amendment) == lab.change("submit", **amendment), "unstable amendment")
    updated = lab.status()
    require(updated["phase"] == "paused" and updated["fixes"] == 1, "amendment consumed budget twice")
    require(updated["candidate"] is None, "paused replacement still exposes an obsolete candidate")
    lab.call("mission", id=lab.id, action="pickup", token=token, reject=True)
    require(updated["submission"]["version"] != old_version, "amendment retained obsolete version")
    lab.change("submit", token=token, name="criteria.md", text="预算外第三版", reject=True)
    lab.change("revoke")
    lab.change("submit", reject=True, **amendment)
    lab.change("resume", token=token, reject=True)
    lab.change("resume", epoch=updated["epoch"], reject=True)
    peer = lab.change("bind")["token"]
    lab.secret = peer
    lab.change("resume", token=peer, reject=True)
    lab.change("cancel", token=peer, reject=True)
    lab.change("post", token=peer, text="交接后仅交资料")
    lab.change("resume")
    final = lab.wait("ready")
    revised = identity(final)
    require(revised[0] != orig[0] and revised[2] > orig[2], "candidate did not change")
    require(final["owner"] == "codex" and final["fixes"] == 1, "owner or budget changed")
    require(sequence(lab.events(final["lead"]["id"]), "request.observed", revised[2], "submissionResult")
            < revised[0], "updated material not returned before sealing")
    attachment = Path(final["candidate"]["path"])/"peer"/"criteria.md"
    require(attachment.read_text(encoding="utf8") == args["text"], "wrong material attached")
    checks = [dict(criterion=c, status="pass", actual="已核对替换后的第二版", evidence="peer/criteria.md")
              for c in final["candidate"]["criteria"]]
    claim = dict(checks=checks, confirm=True)
    lab.change("approve", seq=orig[0], reject=True, **claim)
    lab.change("approve", seq=revised[0], token=peer, reject=True, **claim)
    last = dict(**claim, seq=revised[0], op=key(), epoch=final["epoch"])
    require(lab.change("approve", **last) == lab.change("approve", **last), "lost approval receipt")
    done = lab.wait("delivered")
    require(sum(e["event"] == "delivered" for e in done["history"]) == 1, "delivered twice")
    lab.change("submit", token=peer, name="criteria.md", text="已交付后替换", reject=True)
    print("PASS replacement, revision, token rotation, stale replay and final idempotence", flush=True)
    return dict(mission=lab.id, old=orig, current=revised, fixes=final["fixes"])


def interrupt_question(lab, engine):
    lab.deadline = time.monotonic()+180
    lab.id = lab.call("mission_new", mode="lab", op=key(), owner="external",
                      prompt="[lab-question] 中断后保留问题，核查旧轮次后再答复",
                      review=False, peer=False, maxFixes=0, held=True)["id"]
    lab.log("question_scenario", mission=lab.id)
    lab.secret = lab.change("bind")["token"]
    lab.change("start", token=lab.secret)
    while lab.remaining():
        state = lab.status()
        require(state["phase"] == "working", "missed question interruption point")
        if state["needsAnswer"] and state["lead"]["status"] == "running":
            break
        time.sleep(.035)
    require(engine.poll() is None, "lost private question engine")
    engine.kill()
    engine.wait(timeout=8)
    lab.log("question_interrupted", pid=engine.pid, mission=lab.id, lead=state["lead"]["id"])


def resume_question(lab):
    state = lab.wait("blocked")
    lead = state["lead"]["id"]
    require(state["lead"]["status"] == "unknown" and state["needsAnswer"], "lost unknown question")
    require(sum(e["event"] == "question" for e in state["history"]) == 1, "expected exactly one question")
    lab.change("answer", token=lab.secret, text="核查前不可续接", reject=True)
    lab.change("rework", text="不能绕过待答问题", reject=True)
    require(not any(e["event"] == "answer" for e in lab.status()["history"]), "premature answer was recorded")
    rows = lab.events(lead)
    require(sum(e["kind"] == "turn.dispatch" for e in rows) == 1, "repeated unresolved question")
    require(any(e["kind"] == "files.measured" and e["data"]["afterRecovery"]
                and e["data"]["changed"] == 0 for e in rows), "unexpected recovered question file changes")
    require(not (Path(state["lead"]["path"])/"checkpoint-1.md").exists(), "unexpected interrupted patch")
    lab.call("resolve", id=lead, rev=1, op=key(), confirmed=True,
             reason="演练引擎已停止，检查第一轮无新增记录，问题仍需回复")
    resolved = lab.status()
    require(resolved["lead"]["status"] == "stopped" and resolved["needsAnswer"],
            "confirmation cleared the pending question")
    answer = dict(token=lab.secret, epoch=resolved["epoch"], op=key(), text="请使用 2 号记录")
    require(lab.change("answer", **answer) == lab.change("answer", **answer), "answer replay changed receipt")
    ready = lab.wait("ready")
    require(not ready["needsAnswer"] and ready["fixes"] == ready["maxFixes"] == 0,
            "answer spent repair budget or did not resolve question")
    require(sum(e["event"] == "answer" for e in ready["history"]) == 1, "duplicate answer")
    require(ready["lead"]["rev"] == 2 and (Path(ready["lead"]["path"])/"checkpoint-2.md").is_file(),
            "missing answer continuation")
    rows = lab.events(lead)
    require([e["rev"] for e in rows if e["kind"] == "turn.dispatch"] == [1, 2],
            "answer recovery caused more than one continuation")
    require(sequence(rows,"work.checked",1) < sequence(rows,"work.follow",2) < sequence(rows,"turn.dispatch",2),
            "answer continuation preceded operator confirmation")
    lab.change("answer", token=lab.secret, text="不再重复答复", reject=True)
    lab.log("question_recovered", mission=lab.id, fixes=ready["fixes"], candidate=identity(ready))
    print("PASS interrupted question, confirmation, answer and single continuation", flush=True)
    return dict(mission=lab.id, confirmed=True, answers=1, dispatches=[1,2], fixes=ready["fixes"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path)
    args = parser.parse_args()
    source = args.binaries.resolve(strict=True)
    out = ROOT/"qa-results"/("mission-faults-" + key())
    engine_exe = (ROOT/"dist/engine/bin/codex.exe").resolve(strict=True)
    run = stage(out, source, engine_exe)
    print("TEST", out, flush=True)
    env = {k:v for k,v in os.environ.items() if not k.startswith("NEXT_FORGE_") and k != "FORGE_MISSION_TOKEN"}
    env.update(NEXT_FORGE_HOME=str(out/"home"), NEXT_FORGE_CODEX=str(engine_exe), NEXT_FORGE_PARALLEL="1")
    cli = launch(out, [out/"forge.exe"], cwd=out, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                 encoding="utf8")
    result = dict(run=run.id, source=str(source), passed=False)
    engine = None
    try:
        lab = Lab(cli, run.output)
        lab.deadline = time.monotonic()+20
        lab.call("state")
        engine = private_engine(out,env)
        interrupted = crash(lab, engine)
        engine = private_engine(out,env)
        result["crash"] = recover_unknown(lab, interrupted)
        result["replacement"] = replacement(lab)
        interrupt_question(lab, engine)
        engine = private_engine(out,env)
        result["question"] = resume_question(lab)
        result["passed"] = True
    finally:
        write_json(run.output/"faults.json", result)
        cli.stdin.close()
        cli.wait(timeout=10)
        if engine is not None and engine.poll() is None:
            engine.terminate()
            engine.wait(timeout=8)


if __name__ == "__main__":
    main()
