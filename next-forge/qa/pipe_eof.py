"""From the copy root, run python -B next-forge/qa/pipe_eof.py on Windows."""
import json
import os
from pathlib import Path
import subprocess
import sys
from threading import Thread
import time
from uuid import uuid4

FORGE = Path(__file__).resolve().parents[1]
BASE = FORGE.parent / "target"
sys.path.insert(0, str(FORGE.parent / "next-native-isolated/qa"))
from test_lifecycle import Run, extended_path, recover, wait_for_release, write_json


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def build(run, env):
    target = run.work / "t"
    run.command(["cargo", "build", "--offline", "--locked", "--release", "--bins",
                 "--target-dir", target, "--message-format=json-render-diagnostics"],
                "build.log", cwd=FORGE, env=env, timeout=1800)
    # Use the actual JSON library from this build, without another manifest or dependency.
    with (run.output / "build.log").open(encoding="utf8") as log:
        artifacts = (json.loads(line) for line in log if line.startswith("{"))
        libs = [Path(f) for row in artifacts for f in row.get("filenames", []) if f.endswith(".rlib")]
    # Cargo may use one directory per crate. Avoid the Windows command line length limit.
    search = run.work / "deps.rsp"
    search.write_text("".join(f"-Ldependency={d}\n" for d in sorted({p.parent for p in libs})),
                      encoding="utf8")
    lib = next(p for p in libs if p.name.startswith("libserde_json-"))
    run.command(["rustc", "--edition=2024", "tests/fixtures/pipe_lab.rs", "@" + str(search),
                 *env.get("RUSTFLAGS", "").split(), "--extern", "serde_json=" + str(lib),
                 "-o", run.work / "peer.exe"],
                "peer.log", cwd=FORGE, env=env, timeout=120)
    return target / "release/forge.exe"


class Capture:
    """Independent blocking reads. Only an actual empty read counts as EOF."""
    def __init__(self, run, env, exe, label, args, *, interactive=False):
        self.start = time.monotonic()
        self.label = label
        self.output = run.output
        self.times = {}
        self.streams = {}
        self.first = None
        self.proc = run.lease.popen([exe, *args], cwd=run.work, env=env,
                                    stdin=subprocess.PIPE if interactive else subprocess.DEVNULL,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        self.readers = []
        for name in ("stdout", "stderr"):
            reader = Thread(target=self.drain, args=(name,), daemon=True)
            reader.start()
            self.readers.append(reader)

    def drain(self, name):
        with getattr(self.proc, name) as pipe, (self.output / f"{self.label}.{name}").open("xb") as log:
            lines = []
            for line in pipe:
                self.times.setdefault(name + "First", time.monotonic() - self.start)
                if name == "stdout" and not lines:
                    self.first = line
                log.write(line)
                lines.append(line)
            self.streams[name] = b"".join(lines)
            self.times[name] = time.monotonic() - self.start

    def first_reply(self):
        until(lambda: self.first is not None, 5, f"{self.label} missing first reply")
        return json.loads(self.first)

    def exited(self):
        self.code = self.proc.wait(timeout=15)
        self.times["exit"] = time.monotonic() - self.start
        deadline = time.monotonic() + 2
        for reader in self.readers:
            reader.join(max(0, deadline - time.monotonic()))
        self.late = [s for s in ("stdout", "stderr")
                     if self.times.get(s, float("inf")) > self.times["exit"] + 2]

    def finish(self, error=False, multiple=False):
        for reader in self.readers:
            reader.join(5)
        report = dict(case=self.label, seconds=self.times, exitCode=self.code, late=self.late)
        write_json(self.output / f"{self.label}.json", report)
        print(json.dumps(report), flush=True)
        require(len(self.streams) == 2, report)
        out, err = self.streams["stdout"], self.streams["stderr"]
        if error:
            require(self.code == 1 and not out and "请先用 status" in err.decode(), report)
            return
        require(self.code == 0 and not err and out.endswith(b"\n"), (report, out, err))
        if multiple:
            return [json.loads(line) for line in out.splitlines()]
        require(out.count(b"\n") == 1, report)
        return json.loads(out)


def busy(lock):
    try:
        lock.read_bytes()
    except PermissionError:  # Windows denies a read while engine::serve holds the exclusive lock.
        return True
    except FileNotFoundError:
        pass
    return False


def until(check, timeout, reason):
    deadline = time.monotonic() + timeout
    while not check():
        if time.monotonic() >= deadline:
            raise TimeoutError(reason)
        time.sleep(.05)


def exercise(run, env, exe):
    home = run.work / "home"
    env = {k: v for k, v in env.items() if not k.startswith("NEXT_FORGE_") and k != "FORGE_MISSION_TOKEN"}
    env.update(NEXT_FORGE_HOME=str(home), NEXT_FORGE_PARALLEL="1",
               NEXT_FORGE_CODEX=str(run.work / "peer.exe"), CODEX_HOME=str(run.work / "local"))
    lock = home / "engine.lock"
    late = {}

    def mission(label, *args, turn=None, error=False):
        if turn:
            require(not busy(lock), "expected a cold start")
        watch = None
        cmd = Capture(run, env, exe, label, ["mission", "--json", *args])
        try:
            cmd.exited()
            if cmd.late:
                late[label] = cmd.late
            if turn:
                until((run.work / f"{turn}.ready").is_file, 12, f"{turn} did not start")
                require(busy(lock), "lost the working host")
                if turn == "first":
                    mid = cmd.first_reply()["id"]
                    watch = Capture(run, env, exe, "watch", ["mission", "--json", "watch", mid])
                    require(watch.first_reply()["phase"] == "working" and watch.proc.poll() is None,
                            "watch must stay connected during the turn")
        finally:
            if turn:
                # Even on regression let the work proceed and the host exit naturally.
                cmd.times["release"] = time.monotonic() - cmd.start
                (run.work / f"{turn}.go").touch()
                if watch:
                    watch.exited()
                until(lambda: not busy(lock), 60, "engine did not idle out")
                cmd.times["idle"] = time.monotonic() - cmd.start
        if watch:
            states = watch.finish(multiple=True)
            require(not watch.late and len(states) >= 2 and states[-1]["phase"] == "blocked",
                    "watch failed to report the terminal state")
        return cmd.finish(error)

    created = mission("lab", "lab", "--fixes", "0", "--op", "create", turn="first")
    mid, lead = created["id"], created["lead"]
    require(mid and lead and created == dict(id=mid, lead=lead, op="create", phase="working",
                                             epoch=1), created)
    stopped = mission("blocked", "status", mid)
    require(stopped["phase"] == "blocked" and stopped["fixes"] == stopped["maxFixes"] == 0
            and stopped["checks"][0]["status"] == "fail" and stopped["lead"]["rev"] == 1, stopped)
    seq, epoch = stopped["extension"]["seq"], stopped["epoch"]
    args = ["extend", mid, "1", "--seq", str(seq), "--epoch", str(epoch), "--op", "repair"]
    mission("unconfirmed", *args, error=True)
    receipt = mission("extend", *args, "--confirm", turn="second")
    require(receipt == dict(id=mid, lead=lead, op="repair", epoch=epoch + 1, phase="working",
                            seq=seq, added=1, fixes=1, maxFixes=1, rev=2), receipt)
    done = mission("delivered", "status", mid)
    require(done["phase"] == "delivered" and done["lead"]["id"] == lead and done["lead"]["rev"] == 2
            and done["reviewer"]["id"] != stopped["reviewer"]["id"] and done["checks"][0]["status"] == "pass"
            and done["candidate"]["seq"] > seq and done["candidate"]["approval"] > 0, done)
    candidate = mission("pickup", "pickup", mid)
    require(candidate == dict(done["candidate"], verified=True), candidate)
    print("Re-reviewed and delivered", seq, "->", candidate["seq"], flush=True)

    # The non-mission entry wakes through lib::call. Close stdin after one JSON line.
    require(not busy(lock), "expected the previous host to have exited")
    cmd = Capture(run, env, exe, "resume", [], interactive=True)
    with cmd.proc.stdin as stream:
        stream.write(b'{"cmd":"resume","op":"queue"}\n')
    cmd.exited()
    until(lambda: busy(lock), 10, "queue resume did not wake the host")
    until(lambda: not busy(lock), 60, "queue host did not idle out")
    answer = cmd.finish()
    require(answer == dict(ok=True, result=dict(cmd="resume", op="queue", paused=False,
                                                 at=answer["result"]["at"])), answer)
    if cmd.late:
        late["resume"] = cmd.late

    # A work-scoped MCP connection must accept another request after its first flush.
    mcp = Capture(run, env, exe, "mcp", ["mcp", lead], interactive=True)
    with mcp.proc.stdin as stream:
        stream.write(b'{"id":1,"method":"initialize","params":{}}\n')
        stream.flush()
        require(mcp.first_reply()["result"]["serverInfo"]["name"] == "next-forge", "initialize")
        stream.write(b'{"id":2,"method":"ping"}\n')
    mcp.exited()
    replies = mcp.finish(multiple=True)
    require(not mcp.late and [r["id"] for r in replies] == [1, 2] and replies[1]["result"] == {},
            replies)
    require(not late, f"pipes still open 2s after exit: {late}")


def main():
    require(os.name == "nt", "Windows only")
    os.environ["NEXT_QA_STATE"] = str(BASE / "registry")
    print("Previous tests", recover(), flush=True)
    output = BASE / ("p-" + uuid4().hex[:10])
    output.mkdir(parents=True)
    run = Run(output, suite="forge-pipe-eof")
    print("Evidence", output, run.id, flush=True)
    try:
        with run:
            env = run.env()
            tmp = str(extended_path(Path(env["TMP"])))
            env.update(TMP=tmp, TEMP=tmp, TMPDIR=tmp, NEXT_QA_RESULTS=str(output))
            exercise(run, env, build(run, env))
    finally:
        cleanup = wait_for_release([run.id])
        print("Managed cleanup", cleanup, flush=True)
        require(not cleanup["active"] and not cleanup["pending"], cleanup)
        receipt = json.loads((output / f"cleanup-{run.id}.json").read_text(encoding="utf8"))
        require(receipt["cleanup"] == "done" and receipt["id"] == run.id, receipt)


if __name__ == "__main__":
    main()
