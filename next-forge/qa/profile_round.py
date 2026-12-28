"""One read-only turn per PromptHelper entry, using the real packaged Codex and local Responses."""
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import shutil
import subprocess
import sys
import threading
import time

from structure_lab import environment, CODEX
from mission import ROOT, Lab, key, require
from test_lifecycle import Run, digest, recover, write_json

CATALOG = ROOT.parent / "companion-rust/profiles/profiles.json"
TASK = "请只回复 OK。"


class Receiver(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path != self.server.route + "/v1/responses":
            return self.send_error(404)
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        data = json.loads(raw)
        self.server.requests.append((data, hashlib.sha256(raw).hexdigest()))
        reply = dict(id="msg_" + key(), type="message", role="assistant",
                     content=[dict(type="output_text", text="OK")])
        rid = "resp_" + key()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for row in [dict(type="response.created", response=dict(id=rid)),
                    dict(type="response.output_item.done", item=reply),
                    dict(type="response.completed", response=dict(id=rid,status="completed", output=[]))]:
            self.wfile.write(("data: " + json.dumps(row) + "\n\n").encode())


def messages(data, role):
    for item in data["input"]:
        if item.get("role") != role:
            continue
        body = item.get("content", [])
        if isinstance(body, str):
            yield body
        else:
            for part in body:
                yield part.get("text", "")


def exercise(run, source, report, server):
    for name in ("forge.exe", "next-forge.exe"):
        shutil.copyfile(source / name, run.work / name)
        report[name] = digest(run.work / name)
    env = environment(run)
    report["codex"] = digest(CODEX)
    project = run.work / "empty"
    project.mkdir()
    config = Path(env["CODEX_HOME"]) / "config.toml"
    config.write_text(f'''model_provider="fixture"
check_for_update_on_startup=false
cli_auth_credentials_store="file"
[windows]
sandbox="unelevated"
[analytics]
enabled=false
[feedback]
enabled=false
[model_providers.fixture]
name="Forge prompt check"
base_url="http://127.0.0.1:{server.server_port}{server.route}/v1"
wire_api="responses"
''', encoding="utf8")
    file = run.work / "profiles.json"
    shutil.copyfile(CATALOG, file)
    env["PROMPT_HELPER_DATA_ROOT"] = str(run.work)
    data_file = json.loads(file.read_text(encoding="utf-8-sig"))
    entries = [p for p in data_file["profiles"] if p["id"] != "forge-goal"]
    report["catalogueSha256"] = digest(file)
    originals = {e["id"]: e for e in entries}
    with (run.output / "host.log").open("wb") as log:
        opts = dict(cwd=run.work, env=env, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
        client = run.lease.popen([run.work / "forge.exe"], **opts, stdin=subprocess.PIPE,
                                 stdout=subprocess.PIPE, encoding="utf8")
        try:
            lab = Lab(client, run.output)
            lab.deadline = time.monotonic() + 180
            catalog = lab.call("profiles")
            require(catalog and [e["id"] for e in catalog] == list(originals), "different profile list")
            file.rename(run.work / "source.json")
            bound = []
            for entry in catalog:
                name = entry["id"]
                start = len(server.requests)
                request = dict(op=key(), mode="read", project=str(project), confirm=True,
                               model="gpt-6.1-terra", prompt=TASK, profileId=name, profileDigest=entry["digest"])
                job = lab.call("new", **request)
                while True:
                    w = lab.call("get", id=job["id"])
                    if w["status"] not in ("queued", "starting", "running"):
                        break
                    time.sleep(.18)
                require(w["status"] == "done", name + " " + w["status"] + " " + w["error"])
                require(w["reply"].strip() == "OK" and w["rev"] == 1 and w["thread"] and w["turn"],
                        "expected one completed turn")
                require(len(server.requests) == start+1, "expected one request per profile")
                data, wire_hash = server.requests[start]
                dev = list(messages(data, "developer"))
                require(any(TASK in m for m in messages(data,"user")), "missing task")
                expected = originals[name]["developer"]
                require(w["libraryProfile"]["id"] == name and w["libraryProfile"]["digest"] == entry["digest"],
                        "wrong binding")
                bound.append((request, job, w["libraryProfile"], w["profile"]))
                if expected["mode"] == "replace":
                    require(expected["text"] and sum(s.count(expected["text"]) for s in dev) == 1,
                            "expected one complete profile in developer: " + name)
                else:
                    require(any(w["id"] in s for s in dev), "missing native Forge instructions")
                require(not any(e["developer"]["text"] in s for e in entries if e["id"] != name
                                and e["developer"]["text"] for s in dev), "foreign prompt")
                report["results"].append(dict(profile=name, name=entry["name"], digest=entry["digest"],
                    work=w["id"], thread=w["thread"],turn=w["turn"], requests=1, reply=w["reply"],
                    developerMode=expected["mode"], wireSha256=wire_hash, matched=True))
                print("PASS", name, flush=True)
            # The source was unavailable for all real turns. Change the test copy
            # and replay the same operation IDs without starting another turn.
            for entry in entries:
                entry["developer"] = dict(mode="replace", text="OFFLINE-" + key())
            write_json(file, data_file)
            updated = lab.call("profiles", refresh=True)
            require(len(updated) == len(bound), "incomplete refresh")
            for entry, (request, job, snapshot, text) in zip(updated, bound):
                require(entry["digest"] != snapshot["digest"], "digest unchanged")
                require(lab.call("new", **request) == job, "replay changed original receipt")
                old = lab.call("get", id=job["id"])
                require(old["libraryProfile"] == snapshot and old["profile"] == text
                        and old["rev"] == 1 and old["status"] == "done", "original prompt was changed")
            report.update(createdWithoutSource=True, preservedAfterRefresh=len(bound))
        finally:
            client.stdin.close()
            require(client.wait(timeout=10) == 0, "client failed")
    require(len(report["results"]) == len(server.requests) == len(entries), "incomplete coverage")
    report["passed"] = True


def main():
    source = Path(sys.argv[1]).resolve(strict=True)
    print("RECOVERY", recover(), flush=True)
    out = ROOT.parent / "work" / ("fp-" + key()[:10])
    out.mkdir()
    print("EVIDENCE", out, flush=True)
    with Run(out, suite="forge-profile-round") as run, ThreadingHTTPServer(("127.0.0.1",0),Receiver) as server:
        report = dict(run=run.id, task=TASK, passed=False, results=[])
        server.requests = []
        server.route = "/" + key()
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            exercise(run, source, report, server)
        finally:
            server.shutdown()
            worker.join()
            write_json(out / "profiles.json", report)
    receipt = out / f"cleanup-{run.id}.json"
    # The client wakes a separate Forge host, which exits after its normal
    # idle timeout. Let the managed recoverer collect its lease, never kill it.
    for _ in range(45):
        if receipt.exists():
            break
        time.sleep(1)
        recover(only={run.id})
    require(receipt.is_file(), "cleanup pending: " + run.id)
    state = json.loads(receipt.read_text(encoding="utf8"))
    require(state["cleanup"]=="done" and state["outcome"]=="passed", "pending cleanup")
    print("PASS", receipt, flush=True)


if __name__ == "__main__":
    main()
