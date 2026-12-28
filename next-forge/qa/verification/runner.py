"""Embedded by the trusted binary. Started with -I -S -B -X utf8 -c.
Stdin is opened by Forge only after the child is in a kill-on-close job.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tomllib
import types

request = json.load(sys.stdin)
ticket = request["ticket"]
config = request["config"]
base = Path(request["base"])
qa = "next-native-isolated/qa"
system = Path(config["system"]["SystemRoot"])


def check(ok, msg):
    if not ok:
        raise ValueError(msg)


def module(name, path):
    # No search or bytecode cache in the candidate, including for test_lifecycle.
    mod = types.ModuleType(name)
    sys.modules[name] = mod
    mod.__file__ = str(path)
    exec(compile(request[name], str(path), "exec"), mod.__dict__)
    return mod


life = module("test_lifecycle", base / "test_lifecycle.py")
plain, digest = life.plain, life.digest


def regular(p):
    p = plain(p)
    check(p.is_file() and p.stat().st_nlink == 1, f"not a single ordinary file: {p}")
    return p


def safe_copy(src, dst):
    dst.parent.mkdir(parents=True, exist_ok=True)
    with regular(src).open("rb") as a, dst.open("xb") as b:
        shutil.copyfileobj(a, b)


def inventory(path, copy=None):
    result = {}
    for entry in plain(path).iterdir():
        p = plain(entry)
        if p.is_dir():
            if copy:
                (copy / entry.name).mkdir()
            sub = inventory(p, copy / entry.name if copy else None)
            result.update({str(Path(entry.name) / k): v for k, v in sub.items()})
        else:
            result[entry.name] = digest(regular(p))
            if copy:
                safe_copy(p, copy / entry.name)
    return result


def dependencies(source, cache):
    # Use a private CARGO_HOME, not the operator's config, credentials, build
    # artifacts or unpacked sources. Copy only the locked crates and index data.
    registry = plain(Path(config["registry"]))
    indices = [plain(p) for p in (registry / "index").glob("index.crates.io-*")
               if (p / ".cache").is_dir()]
    check(indices, "missing crates.io sparse offline cache")
    packages = tomllib.loads((source / "next-forge/Cargo.lock").read_text("utf8"))["package"]
    for index in indices:
        def transfer(file):
            if file.exists():
                dest = cache / file.relative_to(registry)
                if not dest.exists():
                    safe_copy(file, dest)
        transfer(index / "config.json")
        for pkg in packages:
            if "source" not in pkg:
                continue
            name = pkg["name"]
            key = name.lower()
            prefix = (str(len(key)) if len(key) < 3 else
                      "3/" + key[0] if len(key) == 3 else key[:2] + "/" + key[2:4])
            transfer(index / ".cache" / prefix / key)
            archive = registry / "cache" / index.name / (name + "-" + pkg["version"] + ".crate")
            if archive.exists():
                check(digest(regular(archive)) == pkg["checksum"], "crate checksum mismatch: " + name)
                transfer(archive)


def run_suite(outer, record):
    source = outer.work / "p"
    source.mkdir()
    sealed = plain(Path(request["seal"]) / "project")
    expected = request["files"]
    tree = life.extended_path(source)
    check(inventory(life.extended_path(sealed), tree) == expected, "sealed inputs changed")
    check(inventory(tree) == expected, "isolated copy differs")
    life.write_json(base / "tested.json", expected)
    project = source / "next-forge"
    for parent in (project, *project.parents):
        for f in (".cargo/config", ".cargo/config.toml"):
            check(not os.path.lexists(parent / f), "unexpected Cargo config: " + str(parent))
        if parent != project:
            check(not os.path.lexists(parent / "Cargo.toml"), "unexpected workspace manifest")
    home = outer.work / "u"
    for key in ("USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA"):
        directory = home / key
        directory.mkdir(parents=True)
        os.environ[key] = str(directory)
    os.environ["CARGO_HOME"] = str(outer.work / "c")
    dependencies(source, life.extended_path(outer.work / "c/registry"))
    tools = config["tools"]
    for tool in tools.values():
        check(digest(plain(Path(tool["path"]))) == tool["sha256"], "tool installation changed")
    cargo = Path(tools["cargo"]["path"])
    os.environ.update(PATH=os.pathsep.join(map(str, [cargo.parent, system / "System32", system])),
                      RUSTC=tools["rustc"]["path"], RUSTDOC=tools["rustdoc"]["path"],
                      RUSTFLAGS="-C linker=rust-lld -C linker-flavor=lld-link",
                      CARGO_NET_OFFLINE="true", CARGO_TERM_COLOR="never",
                      NEXT_QA_RESULTS=str(base), NEXT_QA_STATE=str(base / "inner"))
    suite = module("run_tests", source / qa / "run_tests.py")

    class Managed(life.Run):
        def command(self, argv, log, *, env=None, **kw):
            check("run" not in record and log == "forge.log" and kw == {"cwd": project}
                  and argv == ["cargo", "test", "--locked", "--offline", "--release",
                              "--target-dir", env["CARGO_TARGET_DIR"]], "suite invocation changed")
            record.update(run=self.id, command=[str(cargo), *argv[1:]], cwd=str(project))
            try:
                result = super().command(record["command"], log, env=env, **kw)
            except subprocess.CalledProcessError as err:
                record["exit"] = err.returncode
                raise
            record["exit"] = result.returncode
            return result

    suite.Run = Managed
    sys.argv = [suite.__file__, "forge", "--output", str(base / "suite")]
    try:
        code = suite.main()
        check(code == record["exit"] == 0, "inconsistent managed exit")
    except subprocess.CalledProcessError as err:
        check(err.returncode == record["exit"] != 0, "wrong managed failure")
    check(inventory(tree) == expected, "input modified while testing")
    check(not any((base / "inner").iterdir()), "managed cleanup not complete")


def recover(path):
    # Private per-attempt ledgers only. Never import a path from a previous
    # candidate, and never give recovery authority over another output root.
    if not path.exists():
        return
    for ledger, folder in (("inner", "suite"), ("outer", "copy")):
        directory = plain(path) / ledger
        if directory.exists():
            os.environ["NEXT_QA_STATE"] = str(plain(directory))
            for p in directory.glob("*.json"):
                meta = json.loads(regular(p).read_bytes())
                check(meta["kind"] == "scratch" and meta["output"] == str(path / folder)
                      and meta.get("workId") and re.fullmatch("[a-f0-9]{32}", p.stem),
                      "old ledger mismatch")
            summary = life.recover()
            check(not summary["active"] and not summary["pending"], "prior attempt active or pending")
            for p in directory.iterdir():
                check(p.suffix == ".lock", "unresolved ledger")
                life.Lease(regular(p)).close()
        if (path / folder).exists():
            check(not list(plain(path / folder).glob(".next-work-*")), "unknown prior scratch")


def main():
    plain(base)
    for path in request["previous"]:
        recover(Path(path))
    os.environ["NEXT_QA_STATE"] = str(base / "outer")
    output = base / "copy"
    output.mkdir()
    record = dict(ticket=ticket)
    with life.Run(output, suite="forge-copy", attempt=ticket["attempt"]) as outer:
        record["outer"] = outer.id
        run_suite(outer, record)
    check(not any((base / "outer").iterdir()), "copy cleanup not complete")
    life.write_json(base / "run.json", record)
    return record["exit"]


if __name__ == "__main__":
    try:
        result = main()
    except Exception as exc:
        life.write_json(base / "problem.json", {"why": str(exc)[:1200]})
        raise
    sys.exit(result)
