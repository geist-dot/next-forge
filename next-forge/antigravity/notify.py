"""Single-mission Sidecar. Never sends commands to Forge or impersonates a user."""
import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import time

EVENTS = {"waiting_peer": "Awaiting contribution", "blocked": "Blocked",
          "ready": "Awaiting acceptance", "delivered": "Delivered",
          "decision": "Decision requested Check mission status when available"}
UUID = r"[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}"


class Stop(Exception):
    """Fail closed on changed authority, malformed response or uncertain delivery."""


def require(ok):
    if not ok:
        raise Stop()


def initialize(db, mission, conversation, token):
    require(re.fullmatch("[0-9a-f]{32}", mission) and re.fullmatch(UUID, conversation))
    require(re.fullmatch("[0-9a-f]{64}", token))
    fingerprint = hashlib.sha256(token.encode("ascii")).hexdigest()
    with db:
        db.execute("CREATE TABLE IF NOT EXISTS binding (id INTEGER PRIMARY KEY, mission, recipient, fingerprint)")
        db.execute("CREATE TABLE IF NOT EXISTS outbox (epoch INTEGER, phase TEXT, status TEXT, "
                   "created INTEGER, PRIMARY KEY(epoch,phase))")
        db.execute("INSERT OR IGNORE INTO binding VALUES (1,?,?,?)", (mission, conversation, fingerprint))
        require(db.execute("SELECT mission,recipient,fingerprint FROM binding WHERE id=1").fetchone()
                == (mission, conversation, fingerprint))


def status(run, forge, mission, token, env):
    # One stdio session per poll. No model-provided tool name, target, or command.
    requests = [
        {"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18",
         "capabilities": {}, "clientInfo": {"name": "forge-notify", "version": "0.9"}}},
        {"method": "notifications/initialized"},
        {"id": 2, "method": "tools/call",
         "params": {"name": "forge_mission_status", "arguments": {}}}
    ]
    data = "".join(json.dumps(dict(item, jsonrpc="2.0")) + "\n" for item in requests)
    child = {k: v for k, v in env.items() if not k.upper().startswith("ANTIGRAVITY_")}
    child["FORGE_MISSION_TOKEN"] = token
    r = run([str(forge), "mission-mcp", mission], input=data.encode(), env=child,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=20)
    require(r.returncode == 0)
    init, reply = [json.loads(row) for row in r.stdout.splitlines()]
    require(init["id"] == 1 and init["result"]["serverInfo"]["name"] == "next-forge-mission")
    require(reply["id"] == 2 and reply["result"]["isError"] is False)
    body = json.loads(reply["result"]["content"][0]["text"])
    epoch = body["epoch"]
    require(body["id"] == mission and type(epoch) is int and 0 < epoch < 2**63)
    phase = body["phase"]
    require(isinstance(phase, str) and phase != "decision")
    if phase == "blocked" and body.get("needsAnswer") is True and body.get("help") is not None:
        help_request = body["help"]
        require(isinstance(help_request, dict) and body.get("owner") in ("codex", "external"))
        if body["owner"] != "external":
            # A contributor has no controller capability.
            return epoch, "controller_only", None
        number = help_request["id"]
        require(type(number) is int and 0 < number < 2**63)
        if help_request.get("canAnswer") is True and help_request.get("blocker") is None:
            return epoch, "decision", number
        # Local reconciliation can change readiness without a new epoch.
        # Reserve no notification until the controller can actually respond.
        return epoch, "not_ready", None
    return epoch, phase, None


def tick(db, run, forge, api, mission, recipient, token, env):
    epoch, phase, request = status(run, forge, mission, token, env)
    if phase not in EVENTS:
        return phase != "cancelled"
    # For decisions the numeric key is the durable per-mission question
    # number. Pause/resume and a separate submission can change only epoch.
    key = (request if request is not None else epoch, phase)
    if db.execute("SELECT 1 FROM outbox WHERE epoch=? AND phase=?", key).fetchone():
        return phase != "delivered"
    # Recheck the exact state immediately before reserving a notification.
    if status(run, forge, mission, token, env) != (epoch, phase, request):
        return True
    message = f"NEXT Forge {mission} v{epoch} {EVENTS[phase]}"
    require(re.fullmatch(UUID, recipient) and re.fullmatch("[A-Za-z0-9 ]+", message))
    with db:
        won = db.execute("INSERT OR IGNORE INTO outbox VALUES (?,?,'pending',?)",
                         (*key, int(time.time()))).rowcount
    if won:
        # Commit first. A crash or timeout can mean delivered; never auto-retry.
        public = {k: v for k, v in env.items() if k.upper() != "FORGE_MISSION_TOKEN"}
        r = run([str(api), "send-message", recipient, message], env=public,
                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=20)
        require(r.returncode == 0)
        with db:
            db.execute("UPDATE outbox SET status='accepted' WHERE epoch=? AND phase=?", key)
    return phase != "delivered"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mission", required=True)
    parser.add_argument("--conversation")
    parser.add_argument("--forge", type=Path)
    parser.add_argument("--pending", action="store_true")
    parser.add_argument("--parent", type=int)
    args = parser.parse_args()
    require(re.fullmatch("[0-9a-f]{32}", args.mission))
    root = Path(os.environ["LOCALAPPDATA"]) / "NextForge" / "Notifications"
    path = root / (args.mission + ".sqlite")
    if args.pending:
        require(path.is_file())
        with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as db:
            rows = db.execute("SELECT epoch,phase FROM outbox WHERE status='pending' ORDER BY created")
            for epoch, phase in rows:
                number = f"request {epoch}" if phase == "decision" else epoch
                print(args.mission, number, EVENTS[phase])
        return
    token = os.environ.pop("FORGE_MISSION_TOKEN", "")
    require(os.environ.get("ANTIGRAVITY_LS_ADDRESS") and args.forge and args.conversation
            and args.parent and os.getppid() == args.parent)
    require(re.fullmatch(UUID, args.conversation) and re.fullmatch("[0-9a-f]{64}", token))
    api = Path.home() / ".gemini/antigravity/bin/agentapi.bat"
    require(api.is_file() and args.forge.is_absolute() and args.forge.is_file())
    # A paused Sidecar may lose only its PowerShell launcher. Stop the child
    # before another send, even if the launcher PID is subsequently recycled.
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.OpenProcess.restype = wintypes.HANDLE
    parent = kernel.OpenProcess(0x00100000, False, args.parent)  # SYNCHRONIZE
    require(parent)
    handle = wintypes.HANDLE(parent)

    def run(*argv, **kwargs):
        require(kernel.WaitForSingleObject(handle, 0) == 258)  # WAIT_TIMEOUT
        return subprocess.run(*argv, **kwargs)

    # A mistyped or revoked token must not create the initial binding.
    status(run, args.forge, args.mission, token, os.environ)
    root.mkdir(parents=True, exist_ok=True)
    db = sqlite3.connect(path, timeout=10)
    try:
        initialize(db, args.mission, args.conversation, token)
        while tick(db, run, args.forge, api, args.mission, args.conversation, token, os.environ):
            if kernel.WaitForSingleObject(handle, 15_000) != 258:
                break
    finally:
        db.close()
        kernel.CloseHandle(handle)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit("Forge notification stopped. Check the binding, mission status and pending notifications.")
