r"""Managed offline check. From sui: python -B .\next-forge\qa\mission_notify.py"""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from types import SimpleNamespace
import uuid

ROOT = Path(__file__).resolve().parents[1]
PLUGIN = ROOT / "antigravity"
sys.path.insert(0, str(ROOT.parent / "next-native-isolated/qa"))
from test_lifecycle import Run, recover, write_json


def check(ok):
    if not ok:
        raise AssertionError("unexpected notification behavior")


def offline():
    sys.path.insert(0, str(PLUGIN))
    import notify
    mission = uuid.uuid4().hex
    cid = str(uuid.uuid4())
    secret = uuid.uuid4().hex + uuid.uuid4().hex
    env = {"FORGE_MISSION_TOKEN": secret, "ANTIGRAVITY_LS_ADDRESS": "synthetic"}
    messages = []
    snapshots = []
    rc = 0

    def simulate(argv, **kw):
        if argv[0] == "fake-forge":
            check(argv == ["fake-forge", "mission-mcp", mission])
            check(kw["env"]["FORGE_MISSION_TOKEN"] == secret and "ANTIGRAVITY_LS_ADDRESS" not in kw["env"])
            check(secret.encode() not in kw["input"])
            calls = [json.loads(line) for line in kw["input"].splitlines()]
            check([r["method"] for r in calls] == ["initialize", "notifications/initialized", "tools/call"])
            check(calls[-1]["params"] == dict(name="forge_mission_status", arguments={}))
            epoch, phase = snapshots.pop(0)
            if phase == "invalid":
                return SimpleNamespace(returncode=1)
            body = dict(id=mission, epoch=epoch, phase=phase, reason="DO_NOT_SEND", goal=secret)
            replies = [dict(id=1, result=dict(serverInfo=dict(name="next-forge-mission"))),
                       dict(id=2, result=dict(isError=False, content=[dict(text=json.dumps(body))]))]
            return SimpleNamespace(returncode=0, stdout="\n".join(map(json.dumps, replies)).encode())
        check(argv[:3] == ["fake-api", "send-message", cid] and len(argv) == 4)
        check("FORGE_MISSION_TOKEN" not in kw["env"] and secret not in str(argv))
        check("DO_NOT_SEND" not in str(argv) and "--as-user" not in argv)
        messages.append(argv[3])
        if rc == 99:
            raise subprocess.TimeoutExpired(["fake-api"], 20)
        return SimpleNamespace(returncode=rc)

    def poll(*states):
        check(not snapshots)
        snapshots.extend(states)
        return notify.tick(db, simulate, "fake-forge", "fake-api", mission, cid, secret, env)

    def fails(fn):
        try:
            fn()
        except (notify.Stop, subprocess.TimeoutExpired):
            return
        raise AssertionError("unsafe request accepted")

    db = sqlite3.connect("state.sqlite")
    notify.initialize(db, mission, cid, secret)
    for phase in ("working", "reviewing", "held", "paused"):
        check(poll((1, phase)))
    check(poll((2, "waiting_peer"), (3, "working")) and not messages)
    for epoch, phase in [(4, "waiting_peer"), (5, "blocked")]:
        check(poll(*[(epoch, phase)] * 2))
        check(poll((epoch, phase)))
    check(len(messages) == 2)
    rc = 1
    fails(lambda: poll(*[(6, "ready")] * 2))
    db.close()
    db = sqlite3.connect("state.sqlite")
    notify.initialize(db, mission, cid, secret)
    check(poll((6, "ready")) and len(messages) == 3)
    rc = 99
    fails(lambda: poll(*[(7, "blocked")] * 2))
    check(poll((7, "blocked")) and len(messages) == 4)
    fails(lambda: notify.initialize(db, mission, str(uuid.uuid4()), secret))
    fails(lambda: notify.initialize(db, mission, cid, "0" * 64))
    fails(lambda: poll((8, "ready"), (9, "invalid")))
    check(len(messages) == 4)
    rc = 0
    check(not poll(*[(10, "delivered")] * 2))
    check(not poll((10, "delivered")) and not poll((11, "cancelled")))
    check(messages[-1] == f"NEXT Forge {mission} v10 Delivered")
    check(db.execute("SELECT epoch FROM outbox WHERE status='pending' ORDER BY epoch").fetchall() == [(6,), (7,)])
    db.close()
    check(secret.encode() not in Path("state.sqlite").read_bytes())
    sidecar = json.loads((PLUGIN/"sidecar.example.json").read_text("utf8"))
    check(sidecar["restart_policy"] == "never")
    mcp = json.loads((PLUGIN/"mcp.example.json").read_text("utf8"))["mcpServers"]["next-forge-mission"]
    for example, mode in ((sidecar, "Notify"), (mcp, "Mcp")):
        fields = example["args"]
        check(fields[fields.index("-Mode") + 1] == mode)
        check("-Conversation" in fields and "-Mission" in fields and "-Forge" in fields)
        check("Pair" not in fields and "FORGE_MISSION_TOKEN" not in str(example))
    print(json.dumps(dict(simulated=True, sentExternally=0, accepted=3, pendingSimulated=2,
                          staleSkipped=True, restartDedup=True, authorityStopped=True)))


def main():
    out = ROOT / "qa-results" / ("mission-notify-" + uuid.uuid4().hex)
    out.mkdir(parents=True)
    print("TEST", out, recover(), flush=True)
    with Run(out, suite="mission-notify") as run:
        env = {k: v for k, v in run.env().items() if k.upper() != "FORGE_MISSION_TOKEN"
               and not k.upper().startswith("ANTIGRAVITY_")}
        with run.lease.popen([sys.executable, "-I", "-B", str(Path(__file__).resolve()), "--offline"],
                             cwd=run.work, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE) as p:
            stdout, _ = p.communicate(timeout=30)
            check(p.returncode == 0)
            result = json.loads(stdout)
        ps = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        parse = ("$t=$null; $e=$null; [void][System.Management.Automation.Language.Parser]::ParseFile("
                 "$env:FORGE_TEST_PS,[ref]$t,[ref]$e); if($e.Count){exit 1}")
        run.command([str(ps), "-NoProfile", "-NonInteractive", "-Command", parse],
                    "parse.log", cwd=run.work, env=dict(env, FORGE_TEST_PS=str(PLUGIN/"start.ps1")))
        result["launcherParsed"] = True
        write_json(run.output/"result.json", result)
    receipt = json.loads((out/("cleanup-" + run.id + ".json")).read_text("utf8"))
    print(result, receipt["cleanup"], recover())
    check(receipt["cleanup"] == "done" and not receipt["retained"])


if __name__ == "__main__":
    if sys.argv[1:] == ["--offline"]:
        offline()
    else:
        main()
