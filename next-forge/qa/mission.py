"""Managed integration exercise for Forge missions, using local lab only.

Run from sui with python -B next-forge/qa/mission.py <absolute folder of both binaries>.
Add --edge to run only the single-slot delegation and zero-repair-budget cases.
"""
import argparse
import json
import os
from pathlib import Path
from queue import Empty, Queue
import subprocess
from threading import Thread
import time
from uuid import uuid4

from test_files import launch, stage
from test_lifecycle import digest, plain, write_json

ROOT = Path(__file__).resolve().parents[1]


def key():
    return uuid4().hex


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def receive(stream, replies):
    try:
        for line in stream:
            replies.put(line)
    finally:
        replies.put(None)


class Lab:
    def __init__(self, process, output):
        self.process = process
        self.trace = output / "events.jsonl"
        self.replies = Queue()
        self.secret = None
        self.previous = None
        Thread(target=receive, args=(process.stdout, self.replies), daemon=True).start()

    def log(self, event, **fields):
        row = dict(t=time.time_ns() // 1000000, event=event, **fields)
        text = json.dumps(row, ensure_ascii=False)
        require(not self.secret or self.secret not in text, "token in diagnostic")
        with self.trace.open("a", encoding="utf8") as f:
            print(text, file=f)

    def remaining(self):
        seconds = self.deadline - time.monotonic()
        if seconds <= 0:
            raise TimeoutError("mission exceeded 180s, see events.jsonl")
        return seconds

    def call(self, cmd, *, reject=False, **fields):
        action = fields.get("action", cmd)
        self.remaining()
        self.process.stdin.write(json.dumps(dict(cmd=cmd, **fields)) + "\n")
        self.process.stdin.flush()
        try:
            line = self.replies.get(timeout=self.remaining())
        except Empty:
            raise TimeoutError("timed out during " + action) from None
        require(line is not None, "forge exited during " + action)
        require(not self.secret or self.secret not in line, "response leaked bound token")
        answer = json.loads(line)
        if action != "status" or reject or not answer["ok"]:
            self.log(action, ok=answer["ok"], expected=not reject, op=fields.get("op"),
                     epoch=fields.get("epoch"), bound="token" in fields,
                     error=answer.get("error") if action != "bind" else None)
        if reject:
            require(not answer["ok"], action + " was incorrectly accepted")
            return
        require(answer["ok"], action + " failed, see events.jsonl")
        return answer["result"]

    def create(self, owner, peer, review, held, *, fixes=2, consult=False):
        self.deadline = time.monotonic() + 180
        self.log("scenario", owner=owner, peer=peer, review=review, held=held, maxFixes=fixes, allowConsult=consult)
        self.id = self.call("mission_new", mode="lab", op=key(), owner=owner, peer=peer,
                            prompt="本地桌面演练，核对候选与验收", review=review, held=held,
                            maxFixes=fixes, allowConsult=consult)["id"]
        print("MISSION", owner, self.id, flush=True)
        status = self.status()
        require(status["owner"] == owner and status["peer"] == peer and status["review"] == review,
                "created mission has wrong options")
        require(status["maxFixes"] == fixes and status["allowConsult"] == consult, "incorrect delegation limits")
        return status

    def status(self, **fields):
        state = self.call("mission", id=self.id, action="status", **fields)
        require(state["id"] == self.id and state["epoch"] >= 1, "invalid mission status")
        lead = state.get("lead") or {}
        consult = state.get("consult") or {}
        reviewer = state.get("reviewer") or {}
        candidate = state.get("candidate") or {}
        point = dict(mission=self.id, phase=state["phase"], epoch=state["epoch"], owner=state["owner"],
                     fixes=state["fixes"], lead=lead.get("id"), rev=lead.get("rev"), worker=lead.get("status"),
                     consult=consult.get("id"), consultState=consult.get("status"),
                     reviewer=reviewer.get("id"), reviewState=reviewer.get("status"),
                     submitted=bool(state.get("submission")), seq=candidate.get("seq"),
                     digest=candidate.get("digest"), reason=state.get("reason"),
                     history=[item.get("event") for item in state.get("history", [])])
        if self.previous != point:
            self.log("status", **point)
            self.previous = point
        return state

    def change(self, action, *, epoch=None, op=None, **fields):
        if epoch is None:
            epoch = self.status()["epoch"]
        return self.call("mission", id=self.id, action=action, op=op or key(), epoch=epoch, **fields)

    def wait(self, phase):
        while True:
            state = self.status()
            if state["phase"] == phase:
                return state
            require(state["phase"] not in ("cancelled", "delivered", "blocked"),
                    f"unexpected {state['phase']} while waiting for {phase}: {state.get('reason', '')}")
            time.sleep(min(.25, self.remaining()))

    def events(self, work):
        rows = []
        cursor = 0
        while True:
            page = self.call("events", id=work, after=cursor, limit=300)
            rows.extend(page["events"])
            if not page["more"]:
                return rows
            require(page["cursor"] > cursor, "no progress reading lab events")
            cursor = page["cursor"]


def sequence(events, kind, revision, flag=None):
    for row in events:
        if row["kind"] == kind and row["rev"] == revision and (not flag or row["data"].get(flag) is True):
            return row["seq"]
    raise AssertionError(f"missing {kind} {flag or ''} for revision {revision}")


def identity(state):
    candidate = state["candidate"]
    require(candidate and candidate["digest"] and candidate["seq"] > 0, "missing sealed candidate")
    return candidate["seq"], candidate["digest"], state["lead"]["rev"]


def pickup(lab, state, **fields):
    check = lab.call("mission", id=lab.id, action="pickup", **fields)
    require(check["phase"] == state["phase"] and check["epoch"] == state["epoch"]
            and check["candidate"]["verified"] is True and identity(check) == identity(state),
            "pickup did not verify current candidate")
    lab.log("verified", phase=check["phase"], candidate=identity(check))


def attachment_guard(lab, state, expected):
    pickup(lab, state)
    base = plain(lab.trace.parent / "home" / "deliveries" / state["lead"]["id"])
    candidate = plain(Path(state["candidate"]["path"]))
    require(candidate.parent == base, "unrecognized candidate outside the private fixture")
    file = plain(candidate / "peer" / "acceptance.md")
    saved = file.read_bytes()
    require(file.stat().st_nlink == 1 and saved == expected.encode("utf8"), "unexpected synthetic attachment")
    try:
        file.write_bytes(saved + b"\nLAB_MODIFIED")
        lab.call("mission", id=lab.id, action="pickup", reject=True)
    finally:
        file.write_bytes(saved)
        require(file.read_bytes() == saved, "failed to restore synthetic attachment")
    pickup(lab, state)
    lab.log("attachment_restored", phase=state["phase"], digest=digest(file))


def internal(lab):
    lab.create("codex", peer=False, review=True, held=False)
    done = lab.wait("delivered")
    require(done["fixes"] == 1 and done["lead"]["rev"] == 2, "expected one automatic revision")
    require(done.get("reviewer"), "expected independent review")
    reports = [e["data"]["checks"] for e in done["history"] if e["event"] == "review_report"]
    require(len(reports) == 2 and all(reports) and all(c["status"] == "fail" for c in reports[0])
            and all(c["status"] == "pass" for c in reports[1]), "expected failed then successful review")
    before = identity(done)
    lab.change("post", text="普通消息仅作记录，保留本次交还。")
    after = lab.status()
    require(after["phase"] == "delivered" and identity(after) == before,
            "ordinary message changed approved candidate")
    pickup(lab, after)
    lab.log("pass", scenario="internal", candidate=before)
    print("PASS internal review, revision, delivery and post", flush=True)
    return dict(mission=lab.id, candidate=before, fixes=done["fixes"])


def external(lab):
    initial = lab.create("external", peer=True, review=False, held=True)
    require(initial["phase"] == "held", "external mission should wait for start")
    lab.call("mission", id=lab.id, action="pickup", reject=True)
    lab.secret = lab.change("bind")["token"]
    require(isinstance(lab.secret, str) and lab.secret, "missing token")
    token = lab.secret
    lab.status(token=token)
    lab.change("start", token=token)
    message = dict(token=token, op=key(), text="说明稍后提交，这条消息不算验收成果。")
    first = lab.change("post", **message)
    require(first == lab.change("post", **message), "post replay changed receipt")
    lab.change("post", token=token, op=message["op"], text="同号不同文", reject=True)
    waiting = lab.wait("waiting_peer")
    require(not waiting.get("submission"), "ordinary message replaced peer work")
    sample = "验收样例：检查演练记录与界面入口。"
    lab.change("submit", token=token, name="acceptance.md", text=sample)
    ready = lab.wait("ready")
    require(ready.get("submission"), "missing external submission")
    loaded = sequence(lab.events(ready["lead"]["id"]), "request.observed", 2, "submissionResult")
    require(loaded < identity(ready)[0], "external submission was not received before sealing")
    lab.log("submission_seen", observed=loaded, sealed=ready["candidate"]["seq"])
    pickup(lab, ready, token=token)
    attachment_guard(lab, ready, sample)
    lab.change("pause", token=token)
    paused = lab.wait("paused")
    old = paused["epoch"]
    lab.change("revoke")
    revoked = lab.wait("paused")
    require(revoked["epoch"] > old and revoked["owner"] == "codex", "revoke did not transfer authority")
    lab.call("mission", id=lab.id, action="status", token=token, reject=True)
    lab.change("resume", token=token, reject=True)
    lab.change("resume", epoch=old, reject=True)
    require(lab.status()["phase"] == "paused", "stale operation resumed the mission")
    lab.change("resume")
    current = lab.wait("ready")
    require(current.get("submission"), "takeover lost submitted work")
    before = identity(current)
    candidate = current["candidate"]
    require(candidate["criteria"], "missing acceptance criteria")
    checks = [dict(criterion=c, status="pass", actual="演练候选与外部样例均已交回",
                   evidence=f"本地演练候选 {candidate['seq']} / {candidate['digest']}，外部样例 acceptance.md")
              for c in candidate["criteria"]]
    approval = dict(seq=candidate["seq"], confirm=True, checks=checks)
    for bad in (dict(seq=candidate["seq"] + 1), dict(confirm=False), dict(checks=[]),
                dict(checks=[dict(checks[0], status="fail"), *checks[1:]])):
        lab.change("approve", reject=True, **{**approval, **bad})
        unchanged = lab.status()
        require(unchanged["phase"] == "ready" and identity(unchanged) == before,
                "invalid approval changed candidate")
    lab.change("approve", **approval)
    done = lab.wait("delivered")
    require(identity(done) == before, "approved a different candidate")
    attachment_guard(lab, done, sample)
    lab.log("pass", scenario="external", candidate=before)
    print("PASS external submission, replay, pause, revoke, stale authority, checks and approval", flush=True)
    return dict(mission=lab.id, candidate=before, initialEpoch=initial["epoch"], finalEpoch=done["epoch"])


def edge(lab):
    lab.create("external", peer=False, review=True, held=True, fixes=0, consult=True)
    lab.secret = lab.change("bind")["token"]
    token = lab.secret
    lab.change("bind", token=token, reject=True)
    lab.change("revoke", token=token, reject=True)
    lab.change("submit", token=token, name="undeclared.md", text="未约定交付", reject=True)
    lab.change("start", token=token)
    ready = lab.wait("ready")
    lead, consult, review = ready["lead"], ready["consult"], ready["reviewer"]
    require(consult and consult["duty"] == "consult" and consult["status"] == "done" and consult["reply"],
            "missing completed consultation")
    require(review and len({lead["id"], consult["id"], review["id"]}) == 3, "expected three distinct works")
    require(lead["rev"] == 2 and ready["fixes"] == 0, "consultation integration spent a repair")
    require(sum(e["event"] == "delegated" for e in ready["history"]) == 1, "wrong number of consultations")
    lead_events, consult_events = lab.events(lead["id"]), lab.events(consult["id"])
    order = dict(
        delegated=sequence(lead_events, "request.observed", 1, "delegateResult"),
        leadFinished=sequence(lead_events, "work.end", 1),
        consultStarted=sequence(consult_events, "instance.claimed", 1),
        consultFinished=sequence(consult_events, "work.end", 1),
        consultReceived=sequence(lead_events, "request.observed", 2, "consultResult"),
        sealed=sequence(lead_events, "release.staged", 2),
        verdict=sequence(lab.events(review["id"]), "request.observed", 1, "verdictResult"),
    )
    lab.log("single_slot", **order)
    require(list(order.values()) == sorted(set(order.values())), "invalid order in single-slot mission")
    require([e["seq"] for e in lead_events if e["kind"] == "release.staged"] == [order["sealed"]],
            "lead sealed a candidate before receiving consultation")
    before = identity(ready)
    require(before[0] == order["sealed"], "reviewed candidate mismatch")
    lab.change("rework", text="超出预算", token=token, reject=True)
    lab.change("revoke")
    revoked = lab.wait("paused")
    require(revoked["owner"] == "codex" and revoked["epoch"] > ready["epoch"], "failed to take over")
    for action, fields in [("post", dict(text="旧权限")), ("resume", {}), ("cancel", {})]:
        lab.change(action, token=token, reject=True, **fields)
    lab.change("bind", reject=True)
    lab.change("resume", epoch=ready["epoch"], reject=True)
    lab.change("resume")
    current = lab.wait("ready")
    lab.change("rework", text="接手不能增加预算", reject=True)
    approval = dict(seq=before[0], confirm=True, checks=current["checks"])
    lab.change("approve", token=token, reject=True, **approval)
    still = lab.status()
    require(still["phase"] == "ready" and identity(still) == before and still["fixes"] == 0,
            "denied actions changed the mission")
    lab.change("handoff", confirm=True, reject=True)
    lab.change("pause")
    handoff = dict(confirm=True, epoch=lab.status()["epoch"], op=key())
    require(lab.change("handoff", **handoff) == lab.change("handoff", **handoff), "handoff not idempotent")
    lab.secret = lab.change("bind")["token"]
    lab.change("resume", token=token, reject=True)
    lab.change("resume", token=lab.secret)
    transferred = lab.wait("ready")
    require(identity(transferred) == before and transferred["owner"] == "external"
            and transferred["consult"] == consult and transferred["reviewer"] == review
            and transferred["checks"] == current["checks"] and transferred["maxFixes"] == 0,
            "switching controller lost the work, review or authority bounds")
    lab.change("approve", token=token, reject=True, **approval)
    lab.change("approve", token=lab.secret, **approval)
    require(identity(lab.wait("delivered")) == before, "takeover approved another candidate")
    lab.log("pass", scenario="single_slot", candidate=before)
    print("PASS single-slot consultation, integration, authority change and repair bound", flush=True)
    return dict(mission=lab.id, lead=lead["id"], consult=consult["id"], review=review["id"],
                candidate=before, order=order)


def exhausted(lab):
    lab.create("codex", peer=False, review=True, held=False, fixes=0)
    stopped = lab.wait("blocked")
    require(stopped["fixes"] == 0 and stopped["lead"]["rev"] == 1 and "预算" in stopped["reason"],
            "unexpected block or excess repair")
    require(stopped["checks"] and all(c["status"] == "fail" for c in stopped["checks"]),
            "expected a failed first review")
    require(not stopped.get("consult") and not stopped["candidate"]["approval"], "unexpected delegation or approval")
    lab.change("rework", text="预算外返工", reject=True)
    lab.change("approve", seq=stopped["candidate"]["seq"], confirm=True,
               checks=[dict(row, status="pass") for row in stopped["checks"]], reject=True)
    final = lab.status()
    require(final["phase"] == "blocked" and final["lead"]["rev"] == 1 and final["fixes"] == 0,
            "zero-budget mission was restarted or delivered")
    lab.log("pass", scenario="exhausted", reason=final["reason"])
    print("PASS failed review stops at zero repair budget", flush=True)
    return dict(mission=lab.id, phase=final["phase"], reason=final["reason"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path)
    parser.add_argument("--edge", action="store_true", help="only consultation, takeover and zero budget")
    args = parser.parse_args()
    if not args.binaries.is_absolute():
        parser.error("absolute binary folder required")
    source = args.binaries.resolve(strict=True)
    engine = (ROOT/"dist/engine/bin/codex.exe").resolve(strict=True)
    out = Path(os.environ.get("FORGE_QA_SCRATCH", ROOT/"qa-results")).resolve() / ("mission-" + key())
    run = stage(out, source, engine)
    print("TEST", run.output, flush=True)
    # A staged Forge run owns exact program duplicates, not a Cargo scratch tree.
    env = {k: v for k, v in os.environ.items() if not k.startswith("NEXT_FORGE_")}
    env.pop("FORGE_MISSION_TOKEN", None)
    env.update(NEXT_FORGE_HOME=str(out/"home"), NEXT_FORGE_CODEX=str(engine), NEXT_FORGE_PARALLEL="1")
    result = dict(run=run.id, source=str(source), engine=str(engine), mode="lab", parallel=1, passed=False,
                  edge=args.edge,
                  binaries={n: digest(out/n) for n in ("forge.exe", "next-forge.exe")})
    try:
        process = launch(out, [out/"forge.exe"], cwd=out, env=env, stdin=subprocess.PIPE,
                         stdout=subprocess.PIPE, encoding="utf8")
        try:
            lab = Lab(process, run.output)
            if args.edge:
                result["consultation"] = edge(lab)
                result["exhausted"] = exhausted(lab)
            else:
                result["internal"] = internal(lab)
                result["external"] = external(lab)
        finally:
            process.stdin.close()
            require(process.wait(timeout=12) == 0, "forge process returned nonzero")
        result["passed"] = True
    except BaseException as error:
        result["failure"] = type(error).__name__
        raise
    finally:
        write_json(run.output/"mission.json", result)
    print("ALL PASS", flush=True)


if __name__ == "__main__":
    main()
