"""Embedded host launcher for the explicitly authorized synthetic desk suite.

Only the packaged lifecycle runs here. Candidate Python stays in a separate
restricted Windows session with a fresh profile, temporary copy and registry.
"""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import types


request = json.load(sys.stdin)
ticket = request["ticket"]
base = Path(request["base"])
system = Path(request["config"]["system"]["SystemRoot"])
life = types.ModuleType("test_lifecycle")
life.__file__ = str(base / "test_lifecycle.py")
sys.modules[life.__name__] = life
exec(compile(request["test_lifecycle"], life.__file__, "exec"), life.__dict__)

SANDBOX_ENTRY = """
import os, sys, tempfile, runpy
# On patched Python for Windows, tempfile requests a new OWNER RIGHTS
# descriptor which the restricted token cannot assign. tempfile interprets
# this as a name collision and retries up to TMP_MAX times. Only immediate
# children of the private Run cwd (dir=".") or its tmp inherit their ACL.
# Leave os.mkdir, all application files and all test assertions unchanged.
workspace = os.path.realpath(os.getcwd(), strict=True)
tmp = os.path.join(workspace, "tmp")
tempfile.tempdir = tmp
class PrivateTemp:
    def __getattr__(self, name):
        return getattr(os, name)
    def mkdir(self, path, mode):
        if mode == 0o700 and isinstance(path, str):
            parent, name = os.path.split(path)
            try:
                parent = os.path.realpath(parent or ".", strict=True)
            except (OSError, ValueError):
                return os.mkdir(path, mode)
            if parent in (workspace, tmp) and name not in ("", ".", "..") and ":" not in name:
                return os.mkdir(os.path.join(parent, name))
        return os.mkdir(path, mode)
tempfile._os = PrivateTemp()
sys.path.insert(0, os.getcwd())
runpy.run_path("verify.py", run_name="__main__")
"""


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def regular(path):
    p = life.plain(path)
    require(p.is_file() and p.stat().st_nlink == 1, "expected a single regular file")
    return p


def copy_file(src, dst):
    dst.parent.mkdir(parents=True, exist_ok=True)
    with regular(src).open("rb") as a, dst.open("xb") as b:
        shutil.copyfileobj(a, b)


def inventory(root, dst=None, *, scratch=False):
    result = {}
    for p in life.plain(root).iterdir():
        p = life.plain(p)
        if scratch and p.name == "target":
            require(p.is_dir(), "invalid test output")
            continue
        if p.is_dir():
            child = inventory(p, dst / p.name if dst else None)
            result.update({str(Path(p.name) / name): value for name, value in child.items()})
        else:
            result[p.name] = life.digest(regular(p))
            if dst:
                copy_file(p, dst / p.name)
    return result


def fingerprint(files):
    return hashlib.sha256(json.dumps(files, ensure_ascii=False, sort_keys=True,
                                     separators=(",", ":")).encode()).hexdigest()


def collect(tree):
    target = life.plain(tree / "target")
    outputs = [p for p in target.iterdir() if re.fullmatch(r"c[0-9a-f]{7}", p.name)]
    require(len(outputs) == 1, "missing or ambiguous desk-check output")
    inner = life.plain(outputs[0])
    owners = list(inner.glob(".next-test-*.json"))
    require(len(owners) == 1, "missing or ambiguous inner lease")
    owner = json.loads(regular(owners[0]).read_bytes())
    run = owner["id"]
    require(re.fullmatch("[a-f0-9]{32}", run) and owner["suite"] == "desk-check"
            and owners[0].name == f".next-test-{run}.json", "invalid inner suite")
    require(not list(life.plain(target / "registry").iterdir())
            and not list(inner.glob(".next-work-*")), "inner cleanup still pending")
    for name in (owners[0].name, f"status-{run}.json", f"cleanup-{run}.json", "verify.log"):
        require(regular(inner / name).stat().st_size <= 4 << 20, "oversize evidence")
        copy_file(inner / name, base / "suite" / name)
    return run


def previous():
    for old in request["previous"]:
        path = Path(old)
        if not path.exists():
            continue
        ledger = life.plain(path) / "outer"
        if ledger.exists():
            os.environ["NEXT_QA_STATE"] = str(life.plain(ledger))
            for f in ledger.glob("*.json"):
                data = json.loads(regular(f).read_bytes())
                require(data["kind"] == "scratch" and data["suite"] == "forge-copy"
                        and data["output"] == str(path / "copy") and data.get("workId")
                        and re.fullmatch("[a-f0-9]{32}", f.stem), "untrusted prior ledger")
            summary = life.recover()
            require(not summary["active"] and not summary["pending"], "previous lease unresolved")
        if (path / "copy").exists():
            require(not list(life.plain(path / "copy").glob(".next-work-*")), "prior work remains")


def run_check(outer, record):
    source = Path(request["seal"])
    if ticket.get("purpose") == "team-recheck":
        require(ticket["plan"].get("auditReplay") is True
                and source.name == "snapshot-" + str(ticket["memberRev"])
                and source.parent.name == ticket["work"], "incorrect entry material")
        seal = life.plain(source)
    else:
        seal = life.plain(source / "project")
    tree = outer.work / "p"
    tree.mkdir()
    files = request["files"]
    require(inventory(seal, tree) == files and inventory(tree) == files, "sealed input changed")
    record["before"] = fingerprint(files)
    require(record["before"] == ticket["digest"], "candidate mismatch")
    life.write_json(base / "tested.json", files)
    tools = request["config"]["tools"]
    for spec in tools.values():
        require(life.digest(life.plain(Path(spec["path"]))) == spec["sha256"], "trusted tool changed")
    profile = outer.work / "u"
    for name in ("code", "app", "local", "tmp"):
        (profile / name).mkdir(parents=True)
    env = dict(SystemRoot=str(system), WINDIR=str(system), COMSPEC=str(system / "System32/cmd.exe"),
               PATH=os.pathsep.join(map(str, [system / "System32", system])),
               USERPROFILE=str(profile), HOME=str(profile), CODEX_HOME=str(profile / "code"),
               APPDATA=str(profile / "app"), LOCALAPPDATA=str(profile / "local"),
               TEMP=str(profile / "tmp"), TMP=str(profile / "tmp"), CODEX_DISABLE_TELEMETRY="1",
               CODEX_DISABLE_UPDATE_CHECK="1", PYTHONNOUSERSITE="1", PYTHONDONTWRITEBYTECODE="1")
    # Only the trusted entry template can create a Run. The sole permitted
    # variation is its literal list of local Python filenames. Execute this
    # verified string, never reopen check.py or import candidate modules here.
    entry = regular(tree / "check.py").read_bytes().decode("utf8").replace("\r\n", "\n")
    template = request["run_tests"].replace("\r\n", "\n")
    fixed = '        for name in ("records.py", "desk.py", "verify.py"):'
    pattern = r'(?m)^        for name in \(("[a-zA-Z0-9_]+\.py"(?:, "[a-zA-Z0-9_]+\.py")*)\):$'
    names = re.findall(pattern, entry)
    require(len(names) == 1 and re.sub(pattern, fixed, entry) == template, "unknown check.py template")
    inputs = json.loads("[" + names[0] + "]")
    require(len(set(inputs)) == len(inputs) and "verify.py" in inputs
            and all(name in files for name in inputs), "invalid synthetic input list")
    command = [tools["python"]["path"], "-B", "verify.py"]
    record.update(command=command, entry="check.py", sandbox=tools["sandbox"]["sha256"])
    original = life.Run

    class Managed(original):
        def command(self, argv, log, **kw):
            require("exit" not in record and log == "verify.log" and argv == command
                    and kw == dict(cwd=self.work, timeout=35), "unexpected check invocation")
            cwd = Path(str(life.plain(self.work)).removeprefix("\\\\?\\"))
            require(cwd.samefile(self.work) and inventory(self.work) == {k: files[k] for k in inputs},
                    "sandbox input changed")
            # The restricted token does not receive OWNER RIGHTS from the
            # private 0700 Run directory. Give the existing account explicit
            # access only to this disposable inner workspace, not the seal.
            token = outer.lease.run([str(system / "System32/whoami.exe"), "/user", "/fo", "csv", "/nh"],
                                    env=env, cwd=base, timeout=10, check=True, stdout=subprocess.PIPE)
            sid = re.findall(rb'"(S-1-[0-9-]+)"', token.stdout)
            require(len(sid) == 1, "unable to identify current sandbox owner")
            outer.command([str(system / "System32/icacls.exe"), str(cwd), "/grant",
                           "*" + sid[0].decode() + ":(OI)(CI)M"], "access.log", env=env, cwd=base, timeout=10)
            tmp = cwd / "tmp"
            tmp.mkdir()
            env.update(TEMP=str(tmp), TMP=str(tmp), TMPDIR=str(tmp))
            sandbox = [tools["sandbox"]["path"], "-c", 'windows.sandbox="unelevated"',
                       "-c", 'sandbox_mode="workspace-write"', "-c", "sandbox_workspace_write.network_access=false",
                       "-c", "sandbox_workspace_write.writable_roots=" + json.dumps([str(cwd)]),
                       "sandbox", "--"]
            try:
                # A case may print to stdout while unittest reports to stderr.
                # Preserve their original order so a late buffer flush cannot
                # obscure the final OK line in the combined managed log.
                result = super().command(sandbox + [argv[0], "-I", "-u", "-S", "-B", "-c", SANDBOX_ENTRY],
                                         log, env=env, cwd=cwd, timeout=35)
            except subprocess.CalledProcessError as err:
                record["exit"] = err.returncode
                raise
            record["exit"] = result.returncode
            return result

    original_state = os.environ["NEXT_QA_STATE"]
    original_path = sys.path[:]
    try:
        life.Run = Managed
        path = tree / "check.py"
        with (outer.output / "desk.log").open("x", encoding="utf8") as log, contextlib.redirect_stdout(log):
            exec(compile(entry, str(path), "exec"), dict(__name__="__main__", __file__=str(path)))
    except subprocess.CalledProcessError as exc:
        require(exc.returncode == record.get("exit") != 0, "unknown sandbox result")
    finally:
        life.Run = original
        sys.path[:] = original_path
        os.environ["NEXT_QA_STATE"] = original_state
    # Preserve receipts even on an ordinary nonzero exit. Only the Rust
    # verifier may decide whether this attempt is admissible.
    record["run"] = collect(tree)
    record["after"] = fingerprint(inventory(tree, scratch=True))
    require(record["after"] == ticket["digest"] and inventory(seal) == files,
            "input or seal changed during verification")


def main():
    life.plain(base)
    previous()
    os.environ["NEXT_QA_STATE"] = str(base / "outer")
    output = base / "copy"
    output.mkdir()
    record = dict(ticket=ticket)
    with life.Run(output, suite="forge-copy", attempt=ticket["attempt"]) as outer:
        record["outer"] = outer.id
        run_check(outer, record)
    require(not list((base / "outer").iterdir()), "outer cleanup still pending")
    life.write_json(base / "run.json", record)
    return record["exit"]


try:
    sys.exit(main())
except subprocess.TimeoutExpired as exc:
    # The raw exception contains the complete sandbox command and script.
    # Keep it in driver.log, never in the status read by the reviewer.
    life.write_json(base / "problem.json",
                    dict(why=f"受管命令超过 {exc.timeout:g} 秒，详见 driver.log 和 copy/desk.log"))
    raise
except Exception as exc:
    life.write_json(base / "problem.json", dict(why=str(exc)[:1800]))
    raise
