"""Managed offline QA for explicitly selected Forge structures.

From sui: python -B next-forge/qa/structure_lab.py <absolute folder of both binaries>
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

sys.dont_write_bytecode = True
from mission import Lab, ROOT, identity, key, pickup, require
from test_lifecycle import Run, digest, plain, recover, write_json


VERSION = "0.9.0-preview.7"
GOAL = ROOT.parent / "companion-rust/profiles/goal/Goal.txt"
CODEX = ROOT / "dist/engine/bin/codex.exe"
REQUEST = "保留第一轮记录，并补交第二轮桌面演示核验记录。"
REASON = "需要能独立核查两轮记录。"


def environment(run):
    # Do not pass through the operator's credentials, profile, tools or Forge options.
    system = Path(os.environ["SystemRoot"])
    profile = run.work / "u"
    for name in ("app", "local", "tmp", ".codex"):
        (profile / name).mkdir(parents=True)
    paths = [system / "System32", system, system / "System32/WindowsPowerShell/v1.0"]
    proxy = "http://127.0.0.1:1"
    return dict(
        SystemRoot=str(system), WINDIR=str(system), COMSPEC=str(system / "System32/cmd.exe"),
        PATH=os.pathsep.join(map(str, paths)), USERPROFILE=str(profile), HOME=str(profile),
        TEMP=str(profile / "tmp"), TMP=str(profile / "tmp"), APPDATA=str(profile / "app"),
        LOCALAPPDATA=str(profile / "local"), CODEX_HOME=str(profile / ".codex"),
        CODEX_DISABLE_TELEMETRY="1", CODEX_DISABLE_UPDATE_CHECK="1",
        HTTP_PROXY=proxy, HTTPS_PROXY=proxy, ALL_PROXY=proxy, NO_PROXY="127.0.0.1,localhost",
        NEXT_FORGE_HOME=str(run.output / "home"), NEXT_FORGE_CODEX=str(plain(CODEX)),
        NEXT_FORGE_PARALLEL="2", NEXT_FORGE_LAB_REPAIR="1",
    )


class StructureLab(Lab):
    def remaining(self):
        seconds = self.deadline - time.monotonic()
        if seconds <= 0:
            raise TimeoutError("structure lab exceeded 360s, see events.jsonl")
        return seconds

    def wait_for(self, expected):
        previous = None
        while True:
            state = self.status()
            report = {k: state[k] for k in ("supervision", "rolesAssigned", "rolesCovered",
                                             "roleRequirements", "participants")}
            if report != previous:
                self.log("supervision", mission=self.id, **report)
                previous = report
            if state["phase"] == expected:
                return state
            require(state["phase"] in ("working", "reviewing"),
                    f"unexpected {state['phase']} waiting for {expected}: {state.get('reason')}")
            time.sleep(min(.25, self.remaining()))


def roster(state):
    """Reconcile the public counts with the actual assignments in this snapshot."""
    expected = {"controller": "施工（主控）", "inspector": "监察", "review": "审查（验收成品）"}
    if state["structure"] == "full":
        expected.update(controller="主控", lead="施工")
    held = state["phase"] == "held"
    requirements, participants = state["roleRequirements"], state["participants"]
    require(len(requirements) == len(expected) and {r["role"]: r["label"] for r in requirements} == expected,
            "missing, duplicate or unexpected required role")
    rows = {p["work"]: p for p in participants}
    require(len(rows) == len(participants) and all(rows) and {p["role"] for p in participants} == set(expected),
            "missing or overlapping work assignments")
    threads = [p["thread"] for p in participants if p["thread"]]
    require(len(threads) == len(set(threads)) and (not threads if held else len(threads) == len(rows)),
            "expected no threads while held, and independent threads after delivery")
    for requirement in requirements:
        role = requirement["role"]
        members = [p for p in participants if p["role"] == role]
        require(requirement["minimum"] == 1 and requirement["assigned"] == len(members) >= 1
                and requirement["started"] == sum(bool(p["thread"]) for p in members),
                f"wrong assignment or thread count for {role}")
        require(all(p["label"] == requirement["label"] and p["valid"] is True
                    and p["started"] is bool(p["thread"]) and p["status"]
                    and isinstance(p["current"], bool) for p in members),
                f"invalid {role} participant metadata")
        current, = [p for p in members if p["current"]]
        if not held:
            active = state["reviewer" if role == "review" else role]
            require(current["work"] == active["id"] and current["status"] == active["status"],
                    f"wrong current {role} assignment")
    require(state["rolesAssigned"] is True and state["rolesCovered"] is (not held),
            "incorrect assigned vs started thread coverage")
    return rows


def verify_first_change(state, timeline):
    """Require the first silent edit to reach the active inspector before the lead replies."""
    lead, inspector = state["lead"]["id"], state["inspector"]["id"]
    first = [e for e in timeline if e["work"] == lead and e["rev"] == 1]
    patch, = [e for e in first if e["item"].get("type") == "fileChange"
              and e["item"].get("status") == "completed" and e["item"].get("changes")]
    reply = min(e["at"] for e in first if e["item"].get("type") == "agentMessage")
    end, = [e["at"] for e in first if e["kind"] == "turn/completed"]
    started, = [r for r in state["history"] if r["event"] == "supervision.started"
                and r["data"]["stage"] == "checking" and r["data"]["work"] == inspector
                and r["data"]["leadRev"] == 1 and patch["at"] <= r["at"] < reply]
    obs = started["data"]["observation"]
    require(obs["lead"] == lead and obs["rev"] == 1 and not obs["plan"] and not obs["progress"]
            and not obs["publicMessage"] and obs.get("firstFileChange", {}).get("files") == ["checkpoint-1.md"], "silent edit missing from observation")
    require("桌面演示" not in json.dumps(obs, ensure_ascii=False), "diff leaked to inspector")
    received = []
    for e in timeline:
        item = e["item"]
        if (e["work"] != inspector or item.get("tool") != "forge_mission_context"
                or not item.get("success") or not started["at"] <= e["at"] < reply):
            continue
        ctx = json.loads(item["contentItems"][0]["text"])
        if (ctx["mission"] == state["id"] and ctx["supervision"]["stage"] == "checking"
                and ctx["supervision"]["observations"] == obs):
            received.append(e["at"])
    require(received and reply <= end, "inspector never read the edit before the first public reply")
    repair = [r["data"]["observation"] for r in state["history"] if r["event"] == "supervision.started"
              and r["data"]["stage"] == "checking" and r["data"]["leadRev"] == 2]
    require(any(o["plan"] for o in repair) and all("firstFileChange" not in o for o in repair),
            "planned repair reused or duplicated the silent edit")
    return dict(change=patch["at"], started=started["at"], received=min(received), reply=reply, end=end,
                observation=obs)


def verify_requests(lab, state, roster_rows, reviews, goal_hash):
    """Check every turn, including resumed threads and the superseded first reviewer."""
    structure = state["structure"]
    events = []
    timeline = []
    for work, member in roster_rows.items():
        for item in lab.events(work):
            if lab.silent_first and item["kind"] in ("item/completed", "turn/completed"):
                timeline.append(dict(work=work, rev=item["rev"], at=item["at"], kind=item["kind"],
                                     item=item["data"]["payload"]))
            if item["kind"] in ("context.prepared", "thread.bound", "turn.accepted", "request.observed",
                                "supervision.dispatched", "supervision.repair_dispatched", "release.staged"):
                events.append(dict(work=work, role=member["role"], **item))
    events.sort(key=lambda row: row["seq"])
    write_json(lab.trace.parent / f"{structure}-requests.json", events)
    if lab.silent_first:
        write_json(lab.trace.parent / f"{structure}-first-change.json", verify_first_change(state, timeline))
    prepared, observed, order = {}, {}, []
    bindings, accepted = {}, {}
    for row in events:
        work, role, data = row["work"], row["role"], row["data"]
        turn = work, row["rev"]
        thread = roster_rows[work]["thread"]
        if row["kind"] in ("supervision.dispatched", "supervision.repair_dispatched", "release.staged"):
            continue
        if row["kind"] == "thread.bound":
            require(turn in prepared and turn not in bindings and data["provider"] == "fixture"
                    and data["thread"] == thread, f"wrong Codex binding for {turn}")
            bindings[turn] = row["seq"]
            continue
        if row["kind"] == "turn.accepted":
            require(turn in bindings and data["thread"] == thread and data["turn"],
                    f"missing Codex turn for {turn}")
            accepted[turn] = data["turn"]
            continue
        binding = data["forgeGoal"]
        require(binding["role"] == role and binding["structure"] == structure and binding["instance"],
                f"wrong Goal binding for {turn}")
        if row["kind"] == "context.prepared":
            sandbox = "workspace-write" if work == state["lead"]["id"] else "read-only"
            fresh = row["rev"] == 1
            require(turn not in prepared and data["method"] == ("thread/start" if fresh else "thread/resume")
                    and binding["resumeThread"] == ("" if fresh else thread),
                    f"thread was not created fresh or resumed within the same work for {turn}")
            require(data["sandbox"] == sandbox and binding["mission"] == lab.id
                    and binding["sha256"] == goal_hash and binding["field"] == "baseInstructions",
                    f"wrong sandbox or Goal prepared for {turn}")
            prepared[turn] = binding["instance"]
            continue
        require(turn in bindings and data["mode"] == "仅本地合成服务" and prepared.get(turn) == binding["instance"]
                and binding["verified"] is True and binding["firstTextRole"] == "developer"
                and binding["firstTextSha256"] == goal_hash and binding["developerCopies"] == 1,
                f"unverified Goal in {turn} request {row['seq']}")
        observed[turn] = observed.get(turn, 0) + 1
        if not order or role != order[-1]:
            order.append(role)
    require(set(observed) == set(prepared) == set(bindings) == set(accepted)
            and {w for w, rev in observed if rev == 1} == set(roster_rows),
            "not every role and prepared turn sent a verified fixture request")
    lead = state["lead"]["id"]
    require({rev for work, rev in observed if work == lead} == {1, 2}, "missing builder revision")
    handoff, = [e for e in events if e["kind"] == "supervision.repair_dispatched"]
    decision = handoff["data"]
    inspector = state["inspector"]["id"]
    seen = [e for e in events if e["kind"] == "request.observed" and e["work"] == inspector
            and e["data"].get("repairReview")]
    report = dict(rev=2, work=reviews[0]["work"], seq=reviews[0]["seq"], checks=reviews[0]["checks"])
    require(seen and all(e["data"]["repairReview"] == report for e in seen),
            "preflight did not read the actual failed candidate and findings")
    resumed, = [e for e in events if e["kind"] == "context.prepared" and e["work"] == lead and e["rev"] == 2]
    require(seen[-1]["seq"] < handoff["seq"] < resumed["seq"]
            and decision["inputSha256"] == resumed["data"]["promptSha256"]
            and decision["reviewer"] == report["work"] and decision["candidate"] == report["seq"]
            and decision["status"] == ("risk" if structure == "small" else "clear"),
            "builder resumed without the inspected repair input")
    follow = [e["data"] for e in events if e["kind"] == "request.observed"
              and e["work"] == lead and e["rev"] == 2]
    if structure == "small":
        require(any(e.get("repairAck") and e["repairFinding"] == decision["findingId"]
                    and not e["patchResult"] for e in follow), "missing pre-patch risk disposition")
    else:
        require(not any(e.get("repairFinding") for e in follow), "clear repair inherited a stale risk")
    for revision, review in enumerate(reviews, 1):
        require(any(e["work"] == lead and e["kind"] == "release.staged" and e["rev"] == revision
                    and e["seq"] == review["seq"] for e in events)
                and review["seq"] < bindings[review["work"], 1], "review started before its candidate was sealed")
    if structure == "full":
        require(order[:3] == ["controller", "inspector", "controller"]
                and order.index("lead") >= 3, "construction preceded inspected dispatch")
        dispatch, = [row for row in events if row["kind"] == "supervision.dispatched"]
        first = next(row for row in events if row["work"] == lead and row["kind"] == "context.prepared")
        require(dispatch["seq"] < first["seq"] and dispatch["data"]["inputSha256"] == first["data"]["promptSha256"],
                "builder did not receive the inspected dispatch")
    return [dict(work=w, role=roster_rows[w]["role"], thread=roster_rows[w]["thread"], rev=rev,
                 turn=accepted[w, rev], requests=n) for (w, rev), n in observed.items()]


def verify_roles(lab, state, reserved, goal_hash):
    small = state["structure"] == "small"
    lead, controller, inspector, reviewer = (state[k] for k in ("lead", "controller", "inspector", "reviewer"))
    require(lead["duty"] == "lead" and controller["duty"] == ("lead" if small else "controller")
            and inspector["duty"] == "inspector" and reviewer["duty"] == "review"
            and inspector["status"] == reviewer["status"] == "done"
            and (small or controller["status"] == "done"), "wrong or unfinished role")
    require((lead["id"] == controller["id"]) == small and not state.get("consult"),
            "unexpected controller or delegation")
    history = state["history"]
    reviews = [r["data"] for r in history if r["event"] == "review_report"]
    require(len(reviews) == 2 and reviews[-1]["work"] == reviewer["id"]
            and reviews[-1]["seq"] == state["candidate"]["seq"]
            and all(r["checks"] and all(c["status"] == expected for c in r["checks"])
                    for r, expected in zip(reviews, ["fail", "pass"])), "expected failed then successful review")
    participants = roster(state)
    require(all(work in participants and participants[work]["role"] == p["role"] for work, p in reserved.items()),
            "reserved participants were lost or reassigned")
    require(reserved[reviews[0]["work"]]["role"] == "review" and reviews[1]["work"] not in reserved
            and not participants[reviews[0]["work"]]["current"], "expected reserved review then a fresh review")
    supervision = state["supervision"]
    decision, finding = supervision["decision"], supervision["finding"]
    require(supervision["stage"] == "finished" and not supervision["canRetry"]
            and finding["work"] == inspector["id"] and finding["leadRev"] == 2
            and finding["stage"] == "checking" and finding["status"] == "clear" and finding["evidence"],
            "missing current inspection")
    if small:
        require(decision is None, "small mission unexpectedly dispatched a separate builder")
    else:
        reports = [r["data"] for r in history if r["event"] == "supervision.report"]
        draft, inspection, dispatch = reports[:3]
        require(draft["stage"] == "planning" and inspection["stage"] == "inspecting"
                and inspection["status"] == "risk" and inspection["advice"]
                and dispatch == decision and dispatch["verification"] != draft["verification"],
                "the inspected dispatch did not update the fixture's verification plan")
        require(decision["work"] == controller["id"] and decision["stage"] == "dispatching"
                and decision["plan"] and decision["verification"], "missing final direction")
    checked = {r["data"]["leadRev"] for r in history if r["event"] == "supervision.report"
               and r["data"]["stage"] == "checking" and r["data"]["work"] == inspector["id"]}
    require(checked == {1, 2}, "inspection did not cover both revisions")
    return verify_requests(lab, state, participants, reviews, goal_hash)


def verify_package(lab, state, auth):
    pickup(lab, state, **auth)
    candidate = plain(Path(state["candidate"]["path"]))
    require(candidate.parent == plain(lab.trace.parent / "home" / "deliveries" / state["lead"]["id"]),
            "candidate outside the fixture")
    hashes = {}
    for rev in (1, 2):
        file = plain(candidate / "project" / f"checkpoint-{rev}.md")
        body = file.read_text(encoding="utf8")
        require(f"核验 {rev}" in body, "wrong checkpoint content")
        if state["structure"] == "small" and rev == 2:
            delivered, = [e["data"] for e in state["history"] if e["event"] == "supervision.repair_dispatched"]
            require("监察回执 " + delivered["findingId"] in body, "repair marker missing from sealed file")
        else:
            require("监察回执" not in body, "unexpected repair marker")
        hashes[file.name] = digest(file)
    return hashes


def begin(lab, cli, structure, goal_hash):
    external = structure == "full"
    owner = "external" if external else "codex"
    args = ["mission", "--json", "lab", "--structure", structure, "--held", "--op", key()]
    if external:
        args.extend(["--external", "--original-request", REQUEST, "--user-reason", REASON])
    created = cli(*args)
    lab.id, lab.secret = created["id"], None
    print("MISSION", structure, owner, lab.id, flush=True)
    initial = cli("mission", "--json", "status", lab.id)
    write_json(lab.trace.parent / f"{structure}-held.json", initial)
    reserved = roster(initial)
    require(initial["mode"] == "lab" and initial["phase"] == "held" and initial["review"]
            and not initial["peer"] and initial["owner"] == owner and initial["structure"] == structure,
            "wrong CLI options")
    brief = initial["brief"]
    require(brief["goalSha256"] == goal_hash and brief["actualController"] == owner
            and brief["source"] == ("originalRequest" if external else "prompt")
            and brief["originalRequest"] == (REQUEST if external else initial["goal"])
            and brief["userReason"] == (REASON if external else ""), "wrong original request or attribution")
    auth = {}
    if external:
        lab.secret = lab.change("bind")["token"]
        require(lab.secret, "missing external capability")
        auth = dict(token=lab.secret)
    lab.change("start", **auth)
    return lab.id, auth, brief, reserved


def finish(lab, structure, started, goal_hash):
    lab.id, auth, brief, reserved = started
    lab.secret = auth.get("token")
    lab.previous = None
    external = structure == "full"
    owner = "external" if external else "codex"
    if external:
        ready = lab.wait_for("ready")
        write_json(lab.trace.parent / "full-ready.json", ready)
        roster(ready)
        candidate = ready["candidate"]
        require(not candidate["approval"] and ready["checks"]
                and all(c["status"] == "pass" for c in ready["checks"]), "invalid external approval gate")
        proof = verify_package(lab, ready, auth)
        checks = [dict(criterion=c, status="pass", actual="两轮核验记录均已独立读取并验证编号",
                       evidence=f"project/checkpoint-2.md SHA256 {proof['checkpoint-2.md']}")
                  for c in candidate["criteria"]]
        lab.change("approve", epoch=ready["epoch"], seq=candidate["seq"], confirm=True, checks=checks, **auth)
    done = lab.wait_for("delivered")
    write_json(lab.trace.parent / f"{structure}-delivered.json", done)
    require(done["structure"] == structure and done["owner"] == owner and done["brief"] == brief
            and done["fixes"] == 1 and done["lead"]["rev"] == 2 and done["candidate"]["approval"] > 0,
            "unexpected delivered revision or owner")
    require(not external or identity(ready) == identity(done), "external approval changed the candidate")
    files = verify_package(lab, done, auth)
    turns = verify_roles(lab, done, reserved, goal_hash)
    timing = lab.call("mission", action="timing", id=lab.id)
    write_json(lab.trace.parent / f"{structure}-timing.json", timing)
    require(not timing["partial"] and timing["turns"] == len(turns)
            and sum(timing["exclusiveMs"].values()) == timing["elapsedMs"]
            and {(t["work"], t["rev"]) for t in timing["timeline"]} == {(t["work"], t["rev"]) for t in turns}
            and timing["roles"]["review"]["turns"] == 2, "repair timeline lost a turn or an old review")
    lead = [t for t in timing["timeline"] if t["role"] == "lead"]
    for t in lead:
        if structure == "small" and t["rev"] == 1:
            continue
        event = "supervision.dispatched" if t["rev"] == 1 else "supervision.repair_dispatched"
        dispatched, = [e["at"] for e in done["history"] if e["event"] == event]
        require(t["eligibleAt"] == dispatched <= t["claimedAt"], "counted reserved work as queued")
    print("PASS", structure, len(turns), "turns", sum(t["requests"] for t in turns), "requests", flush=True)
    return dict(mission=lab.id, owner=owner, candidate=identity(done), checkpoints=files, turns=turns,
                participants=done["participants"], roleRequirements=done["roleRequirements"],
                rolesCovered=done["rolesCovered"])


def exercise(run, result):
    settings = environment(run)
    if result["silentFirst"]:
        # Each concurrent lead and its inspector can run without waiting for a slot.
        settings.update(NEXT_FORGE_PARALLEL="4", NEXT_FORGE_LAB_FIRST_CHANGE="1")
    with (run.output / "host.log").open("wb") as log:
        opts = dict(cwd=run.work, env=settings, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
        exe = run.work / "forge.exe"
        deadline = time.monotonic() + 360

        def cli(*args):
            cmd = run.lease.run([exe, *args], **opts, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                encoding="utf8", timeout=max(.01, deadline - time.monotonic()), check=True)
            return json.loads(cmd.stdout)

        (run.work / "forge-structure-preview.flag").write_text("isolated\n", encoding="utf8")
        override = settings.pop("NEXT_FORGE_HOME")
        trial_home = Path(settings["LOCALAPPDATA"]) / "NextForge-Structure-20261227"
        require(Path(cli("info")["home"]) == trial_home, "trial would share the default Forge store")
        result["isolatedDefault"] = True
        settings["NEXT_FORGE_HOME"] = override
        info = result["info"] = cli("info")
        require(info["version"] == VERSION and Path(info["home"]) == run.output / "home"
                and Path(info["local"]) == Path(settings["CODEX_HOME"]) and Path(info["codex"]) == CODEX,
                "wrong build, Forge store or Codex fixture")
        # Start only the headless service and retain its lease through its normal idle shutdown.
        engine = run.lease.popen([run.work / "next-forge.exe", "--engine"], **opts,
                                 stdin=subprocess.DEVNULL, stdout=log)
        try:
            lock = run.output / "home" / "engine.lock"
            until = time.monotonic() + 15
            while not lock.exists() or not lock.stat().st_size:
                require(engine.poll() is None and time.monotonic() < until, "engine failed to start")
                time.sleep(.05)
            client = run.lease.popen([exe], **opts, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf8")
            try:
                lab = StructureLab(client, run.output)
                lab.silent_first = result["silentFirst"]
                lab.deadline = deadline
                running = {kind: begin(lab, cli, kind, result["goalSha256"])
                           for kind in ("small", "full")}
                spans = {}
                for structure, started in running.items():
                    result[structure] = finish(lab, structure, started, result["goalSha256"])
                    payload = run.output / f"{structure}-requests.json"
                    times = [row["at"] for row in json.loads(payload.read_text(encoding="utf8"))
                             if row["kind"] == "request.observed"]
                    spans[structure] = (min(times), max(times))
                result["requestWindowOverlapMs"] = (min(end for start, end in spans.values())
                                                    - max(start for start, end in spans.values()))
                require(result["requestWindowOverlapMs"] > 0, "both strategies must run concurrently")
                for field in ("work", "thread"):
                    small, full = ({r[field] for r in result[k]["participants"]} for k in ("small", "full"))
                    require(small.isdisjoint(full), f"{field} reused across missions")
                result["independentThreads"] = True
            finally:
                client.stdin.close()
                require(client.wait(timeout=12) == 0, "forge process failed")
        finally:
            require(engine.wait(timeout=45) == 0, "headless engine failed")
        require(not (run.output / "home" / "engine-error.txt").exists(), "engine reported failure")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binaries", type=Path)
    parser.add_argument("--silent-first", action="store_true",
                        help="Start both leads without a plan and verify in-flight inspector delivery")
    args = parser.parse_args()
    if not args.binaries.is_absolute():
        parser.error("absolute binary folder required")
    source = args.binaries.resolve(strict=True)
    print("RECOVERY", recover(), flush=True)
    out = ROOT.parent / "work" / ("fs-" + key()[:10])
    out.mkdir(parents=True, exist_ok=False)
    print("TEST", out, flush=True)
    with Run(out, suite="forge-structure-lab") as run:
        result = dict(run=run.id, source=str(source), passed=False, binaries={}, silentFirst=args.silent_first)
        try:
            for name in ("forge.exe", "next-forge.exe"):
                shutil.copyfile(source / name, run.work / name)
                result["binaries"][name] = digest(run.work / name)
            result.update(goalSha256=digest(GOAL), codexSha256=digest(CODEX))
            exercise(run, result)
            result["passed"] = True
        except BaseException as exc:
            result["failure"] = type(exc).__name__
            raise
        finally:
            write_json(out / "structure.json", result)
    receipt = out / f"cleanup-{run.id}.json"
    if not receipt.is_file():
        print("RECOVERY", recover(only={run.id}), flush=True)
    cleanup = json.loads(plain(receipt).read_text(encoding="utf8"))
    require(cleanup["cleanup"] == "done" and cleanup["outcome"] == "passed", "incomplete cleanup")
    print("ALL PASS", receipt, flush=True)


if __name__ == "__main__":
    main()
