"""Managed, offline Sidecar regression. Run from the isolated project root."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from types import SimpleNamespace
import uuid

FORGE = Path(__file__).resolve().parents[1]
BASE = FORGE.parent / "target"


def offline():
    sys.path.insert(0, str(FORGE / "qa"))
    import mission_notify

    # Also run the existing delivery, redaction, credential and restart cases.
    mission_notify.offline()
    import notify

    mid = uuid.uuid4().hex
    cid = str(uuid.uuid4())
    token = uuid.uuid4().hex + uuid.uuid4().hex
    env = {"FORGE_MISSION_TOKEN": token}
    states = []
    sent = []

    def state(epoch, number=1, owner="external", phase="blocked"):
        return dict(id=mid, epoch=epoch, owner=owner, phase=phase,
                    needsAnswer=True, help=dict(id=number, kind="review",
                    canAnswer=phase == "blocked", request="PRIVATE"))

    def simulate(argv, **kw):
        if argv[0] == "mock":
            calls = [json.loads(line) for line in kw["input"].splitlines()]
            assert argv == ["mock", "mission-mcp", mid]
            assert len(calls) == 3
            assert calls[2]["params"] == dict(name="forge_mission_status", arguments={})
            rows = [dict(id=1, result=dict(serverInfo=dict(name="next-forge-mission"))),
                    dict(id=2, result=dict(isError=False, content=[dict(text=json.dumps(states.pop(0)))]))]
            return SimpleNamespace(returncode=0, stdout="\n".join(map(json.dumps, rows)).encode())
        assert argv[:3] == ["mock-api", "send-message", cid] and len(argv) == 4
        assert "FORGE_MISSION_TOKEN" not in kw["env"]
        assert "PRIVATE" not in argv[3] and token not in argv[3]
        sent.append(argv[3])
        if len(sent) == 2:
            raise subprocess.TimeoutExpired("mock-api", 20)
        return SimpleNamespace(returncode=0)

    def poll(*snapshots):
        assert not states
        states.extend(snapshots)
        db = sqlite3.connect("requests.sqlite")
        try:
            notify.initialize(db, mid, cid, token)
            assert notify.tick(db, simulate, "mock", "mock-api", mid, cid, token, env)
            assert not states
        finally:
            db.close()

    poll(state(3, owner="codex"))
    poll(state(4), state(5))
    poll(state(5), state(5, 2))
    poll(state(6), state(7, phase="working"))
    # A local resolve may change readiness without changing epoch, request
    # number or mission. Never spend the one reminder before that happens.
    waiting = state(8)
    waiting["help"].update(kind="lead", canAnswer=False,
                           blocker=dict(id="consult", status="unknown"))
    ready = state(8)
    ready["help"].update(kind="lead", blocker=None)
    poll(waiting)
    poll(ready, waiting)
    poll(waiting)
    failed = state(8)
    failed["help"].update(kind="lead", canAnswer=False,
                          blocker=dict(id="lead", status="files.unavailable"))
    poll(failed)
    poll(ready, failed)
    poll(failed)
    assert not sent
    poll(ready, ready)
    poll(ready)
    poll(state(9, phase="paused"))
    poll(state(10))
    poll(state(11))
    assert sent == [f"NEXT Forge {mid} v8 Decision requested Check mission status when available"]
    try:
        poll(state(12, 2), state(12, 2))
    except subprocess.TimeoutExpired:
        pass
    else:
        raise AssertionError("timeout was ignored")
    poll(state(14, 2))
    assert len(sent) == 2
    db = sqlite3.connect("requests.sqlite")
    try:
        assert db.execute("SELECT epoch,phase,status FROM outbox ORDER BY epoch").fetchall() == [
            (1, "decision", "accepted"), (2, "decision", "pending")]
    finally:
        db.close()
    assert token.encode() not in Path("requests.sqlite").read_bytes()
    print("PASS decision identity, owner, stale recheck, deferred response, same-epoch consult resolution, failed measurement, restart, timeout, redaction; real sends 0")


def main():
    os.environ["NEXT_QA_STATE"] = str(BASE / "registry")
    sys.path.insert(0, str(FORGE.parent / "next-native-isolated/qa"))
    from test_lifecycle import Run, recover

    print("Previous tests", recover())
    out = BASE / ("n-" + uuid.uuid4().hex[:10])
    out.mkdir(parents=True)
    print("Evidence", out, flush=True)
    try:
        with Run(out, suite="notify-help") as run:
            env = {k: v for k, v in run.env().items() if k.upper() != "FORGE_MISSION_TOKEN"
                   and not k.upper().startswith("ANTIGRAVITY_")}
            run.command([sys.executable, "-I", "-B", str(Path(__file__).resolve()), "--child"],
                        "notify.log", cwd=run.work, env=env, stdin=subprocess.DEVNULL)
    finally:
        print((out / "notify.log").read_text(encoding="utf8"))
        receipt = json.loads((out / ("cleanup-" + run.id + ".json")).read_text(encoding="utf8"))
        print(run.id, receipt["cleanup"], recover())
        assert receipt["cleanup"] == "done" and not receipt["retained"]


if __name__ == "__main__":
    if sys.argv[1:] == ["--child"]:
        if not Path(os.environ["LAB"]).samefile(Path.cwd()):
            raise SystemExit("managed scratch directory required")
        offline()
    elif not sys.argv[1:]:
        main()
    else:
        raise SystemExit("run without arguments")
